//! Retained mail against a scripted IMAP peer: a small in-process server that
//! answers the commands the downloader sends from a mutable model of folders,
//! so tests can add, expunge and move mail or reset a folder's UIDVALIDITY
//! between passes, hold a body fetch open, and count every connection.
use super::*;
use std::collections::BTreeMap as Map;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const ACCOUNT: &str = "imap:reader@example.invalid";

#[derive(Clone)]
struct Message {
    date: i64,
    flags: Vec<&'static str>,
    raw: Vec<u8>,
}

struct Folder {
    name: String,
    attributes: String,
    validity: u32,
    next: u32,
    messages: Map<u32, Message>,
}

#[derive(Default)]
struct Model {
    folders: Vec<Folder>,
    log: Vec<String>,
    connections: usize,
    /// Body fetches wait for `release` while set.
    hold: bool,
    list_delay: Duration,
}

#[derive(Clone)]
struct Peer {
    model: Arc<std::sync::Mutex<Model>>,
    release: Arc<Notify>,
    port: u16,
    server: Arc<std::sync::Mutex<Option<JoinHandle<()>>>>,
}

fn message(n: u32, date: i64, words: &str, body_bytes: usize) -> Message {
    let mut raw = format!(
        "From: Sender {n} <sender{n}@example.invalid>\r\nTo: Reader <reader@example.invalid>\r\nSubject: Note {n} {words}\r\nMessage-ID: <{n}@example.invalid>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nBody of note {n}: {words}\r\n"
    )
    .into_bytes();
    while raw.len() < body_bytes {
        raw.extend_from_slice(b"filler line for a large message body\r\n");
    }
    Message {
        date,
        flags: vec![],
        raw,
    }
}

fn internal_date(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap()
        .format("%d-%b-%Y %H:%M:%S +0000")
        .to_string()
}

fn set(spec: &str, highest: u32) -> Vec<(u32, u32)> {
    spec.split(',')
        .map(|part| {
            let bound = |s: &str| {
                if s == "*" {
                    highest
                } else {
                    s.parse().unwrap()
                }
            };
            match part.split_once(':') {
                Some((a, b)) => {
                    let (a, b) = (bound(a), bound(b));
                    (a.min(b), a.max(b))
                }
                None => (bound(part), bound(part)),
            }
        })
        .collect()
}

impl Peer {
    async fn start(folders: Vec<(&str, &str)>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let model = Arc::new(std::sync::Mutex::new(Model {
            folders: folders
                .into_iter()
                .enumerate()
                .map(|(i, (name, attributes))| Folder {
                    name: name.into(),
                    attributes: attributes.into(),
                    validity: 100 + i as u32,
                    next: 1,
                    messages: Map::new(),
                })
                .collect(),
            ..Default::default()
        }));
        let release = Arc::new(Notify::new());
        let server = {
            let model = model.clone();
            let release = release.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        return;
                    };
                    model.lock().unwrap().connections += 1;
                    tokio::spawn(serve(stream, model.clone(), release.clone()));
                }
            })
        };
        Self {
            model,
            release,
            port,
            server: Arc::new(std::sync::Mutex::new(Some(server))),
        }
    }
    fn params(&self) -> Value {
        json!({"settings":{"imapHost":"127.0.0.1","imapPort":self.port,"username":"reader","insecure":true,"testPlaintext":true},"credential":format!("reader:secret-{}", self.port),"oauth":false})
    }
    fn add(&self, folder: &str, message: Message) -> u32 {
        let mut model = self.model.lock().unwrap();
        let folder = model.folders.iter_mut().find(|f| f.name == folder).unwrap();
        let uid = folder.next;
        folder.next += 1;
        folder.messages.insert(uid, message);
        uid
    }
    fn expunge(&self, folder: &str, uid: u32) -> Message {
        let mut model = self.model.lock().unwrap();
        let folder = model.folders.iter_mut().find(|f| f.name == folder).unwrap();
        folder.messages.remove(&uid).unwrap()
    }
    /// A new UIDVALIDITY: the same messages under new UIDs.
    fn renumber(&self, folder: &str) {
        let mut model = self.model.lock().unwrap();
        let folder = model.folders.iter_mut().find(|f| f.name == folder).unwrap();
        folder.validity += 1000;
        let messages: Vec<Message> = std::mem::take(&mut folder.messages).into_values().collect();
        folder.next = 500;
        for message in messages {
            folder.messages.insert(folder.next, message);
            folder.next += 1;
        }
    }
    fn hold(&self, hold: bool) {
        self.model.lock().unwrap().hold = hold;
        if !hold {
            self.release.notify_waiters();
        }
    }
    fn log(&self) -> Vec<String> {
        self.model.lock().unwrap().log.clone()
    }
    fn connections(&self) -> usize {
        self.model.lock().unwrap().connections
    }
    /// Stops accepting connections (the network is gone).
    fn close(&self) {
        if let Some(server) = self.server.lock().unwrap().take() {
            server.abort();
        }
    }
}

async fn serve(
    stream: tokio::net::TcpStream,
    model: Arc<std::sync::Mutex<Model>>,
    release: Arc<Notify>,
) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read);
    if write.write_all(b"* OK ready\r\n").await.is_err() {
        return;
    }
    let mut selected: Option<String> = None;
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        let line = line.trim_end().to_owned();
        let command = line.strip_prefix("O1 ").unwrap_or(&line).to_owned();
        model.lock().unwrap().log.push(command.clone());
        let upper = command.to_ascii_uppercase();
        let reply: Vec<u8> = if upper.starts_with("LOGIN") {
            b"O1 OK signed in\r\n".to_vec()
        } else if upper == "CAPABILITY" {
            b"* CAPABILITY IMAP4rev1\r\nO1 OK caps\r\n".to_vec()
        } else if upper.starts_with("LIST") {
            let delay = model.lock().unwrap().list_delay;
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let model = model.lock().unwrap();
            let mut out = String::new();
            for folder in &model.folders {
                out.push_str(&format!(
                    "* LIST ({}) \"/\" \"{}\"\r\n",
                    folder.attributes, folder.name
                ));
            }
            out.push_str("O1 OK listed\r\n");
            out.into_bytes()
        } else if upper.starts_with("SELECT ") {
            let name = command[7..].trim_matches('"').to_owned();
            let model = model.lock().unwrap();
            match model.folders.iter().find(|f| f.name == name) {
                Some(folder) if !folder.attributes.contains("Noselect") => {
                    selected = Some(name.clone());
                    format!(
                        "* {} EXISTS\r\n* OK [UIDVALIDITY {}] ok\r\n* OK [UIDNEXT {}] ok\r\nO1 OK [READ-WRITE] selected\r\n",
                        folder.messages.len(),
                        folder.validity,
                        folder.next
                    )
                    .into_bytes()
                }
                _ => b"O1 NO no such mailbox\r\n".to_vec(),
            }
        } else if let Some(rest) = command.strip_prefix("UID FETCH ") {
            let (spec, items) = rest.split_once(' ').unwrap();
            if items.contains("BODYSTRUCTURE") {
                b"O1 NO structure unavailable\r\n".to_vec()
            } else {
                let bodies = items.contains("BODY.PEEK[]");
                if bodies && model.lock().unwrap().hold {
                    // Answered only once released, and then not at all:
                    // the client must give up on its own.
                    release.notified().await;
                    return;
                }
                let model = model.lock().unwrap();
                let folder = model
                    .folders
                    .iter()
                    .find(|f| Some(&f.name) == selected.as_ref())
                    .unwrap();
                let highest = folder.messages.keys().last().copied().unwrap_or(1);
                let ranges = set(spec, highest);
                let mut out = Vec::new();
                for (seq, (uid, message)) in folder.messages.iter().enumerate() {
                    if !ranges.iter().any(|(a, b)| uid >= a && uid <= b) {
                        continue;
                    }
                    if items == "(UID)" {
                        out.extend(format!("* {} FETCH (UID {uid})\r\n", seq + 1).into_bytes());
                        continue;
                    }
                    let mut row = format!(
                        "* {} FETCH (UID {uid} FLAGS ({}) INTERNALDATE \"{}\" RFC822.SIZE {}",
                        seq + 1,
                        message.flags.join(" "),
                        internal_date(message.date),
                        message.raw.len()
                    )
                    .into_bytes();
                    if bodies {
                        row.extend(format!(" BODY[] {{{}}}\r\n", message.raw.len()).into_bytes());
                        row.extend_from_slice(&message.raw);
                    }
                    row.extend_from_slice(b")\r\n");
                    out.extend(row);
                }
                out.extend_from_slice(b"O1 OK fetched\r\n");
                out
            }
        } else if upper == "LOGOUT" {
            let _ = write.write_all(b"* BYE\r\nO1 OK bye\r\n").await;
            return;
        } else {
            b"O1 OK done\r\n".to_vec()
        };
        if write.write_all(&reply).await.is_err() {
            return;
        }
    }
}

struct Fixture {
    root: std::path::PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "omamail-offline-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }
    fn sync(&self, peer: &Peer, timing: Timing) -> OfflineSync {
        let params = peer.params();
        OfflineSync::with(
            Some(Root::new(self.root.clone())),
            Arc::new(move |account| {
                let params = params.clone();
                Box::pin(async move {
                    assert_eq!(account, ACCOUNT);
                    Ok(params)
                })
            }),
            Arc::new(|| {
                Ok(vec![
                    (ACCOUNT.to_owned(), "imap".to_owned()),
                    ("gmail:other@example.invalid".to_owned(), "gmail".to_owned()),
                ])
            }),
            timing,
        )
    }
    fn store_dir(&self) -> std::path::PathBuf {
        self.root
            .join("omamail/offline")
            .join(crate::cache::offline::account_directory(ACCOUNT))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn quick() -> Timing {
    Timing {
        reconcile: Duration::from_secs(3600),
        backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(200),
        recheck: Duration::from_millis(100),
        reserve: 0,
    }
}

async fn status(sync: &OfflineSync) -> Value {
    sync.call("offline.status", &json!({"accountId":ACCOUNT}))
        .await
        .unwrap()["accounts"][0]
        .clone()
}

/// Waits (up to 30 s) until the account's status satisfies `done`.
async fn until(sync: &OfflineSync, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let current = status(sync).await;
        if done(&current) {
            return current;
        }
        assert!(Instant::now() < deadline, "status never settled: {current}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn until_log(peer: &Peer, wanted: impl Fn(&str) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !peer.log().iter().any(|line| wanted(line)) {
        assert!(Instant::now() < deadline, "never sent: {:?}", peer.log());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn list(sync: &OfflineSync, mailbox: &str, query: &str) -> Value {
    sync.call(
        "offline.list",
        &json!({"accountId":ACCOUNT,"mailbox":mailbox,"query":query,"limit":50,"now":0}),
    )
    .await
    .unwrap()
}

fn subjects(page: &Value) -> Vec<String> {
    page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["subject"].as_str().unwrap().to_owned())
        .collect()
}

const DAY: i64 = 86_400_000;
const BASE: i64 = 1_780_000_000_000;

async fn three_folders() -> Peer {
    let peer = Peer::start(vec![
        ("INBOX", ""),
        ("Sent", "\\Sent"),
        ("Archive", "\\HasChildren \\Noselect"),
        ("Archive/2025", ""),
    ])
    .await;
    // Arrival order is not UID order, and newest mail is spread across folders.
    peer.add("INBOX", message(1, BASE + 2 * DAY, "quarterly budget", 0));
    peer.add("INBOX", message(2, BASE + 6 * DAY, "garden party", 0));
    peer.add("Sent", message(3, BASE + 5 * DAY, "re budget", 0));
    peer.add("Sent", message(4, BASE + DAY, "travel plans", 0));
    peer.add(
        "Archive/2025",
        message(5, BASE + 7 * DAY, "annual report", 1_200_000),
    );
    peer.add("Archive/2025", message(6, BASE, "old receipt", 0));
    peer
}

#[tokio::test]
async fn a_slow_inventory_leaves_time_to_download_mail() {
    let fixture = Fixture::new("slow-list");
    let peer = Peer::start(vec![("INBOX", "")]).await;
    peer.add("INBOX", message(1, BASE, "budget", 0));
    peer.model.lock().unwrap().list_delay = Duration::from_millis(120);
    let mut timing = quick();
    timing.reconcile = Duration::from_millis(80);
    let sync = fixture.sync(&peer, timing);
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    // By the next inventory the first message must have been downloaded.
    until(&sync, |s| {
        s["downloaded"] == 1
            || peer
                .log()
                .iter()
                .filter(|line| line.starts_with("LIST"))
                .count()
                >= 2
    })
    .await;
    let downloaded = status(&sync).await["downloaded"].clone();
    sync.shutdown().await;
    assert_eq!(downloaded, 1);
}

#[tokio::test]
async fn an_account_is_downloaded_newest_first_and_read_back_without_the_network() {
    let fixture = Fixture::new("download");
    let peer = three_folders().await;
    let sync = fixture.sync(&peer, quick());
    let mut events = sync.subscribe();
    // Unsupported providers and attachments are refused before anything is kept.
    assert_eq!(
        sync.call(
            "offline.configure",
            &json!({"accountId":"gmail:other@example.invalid","enabled":true})
        )
        .await,
        Err("offline_unsupported_provider")
    );
    assert_eq!(
        sync.call(
            "offline.configure",
            &json!({"accountId":ACCOUNT,"enabled":true,"attachments":true})
        )
        .await,
        Err("offline_attachments_unsupported")
    );
    let configured = sync
        .call(
            "offline.configure",
            &json!({"accountId":ACCOUNT,"enabled":true,"attachments":false}),
        )
        .await
        .unwrap();
    assert_eq!(configured["enabled"], true);
    assert_eq!(configured["supported"], true);
    assert_eq!(configured["budgetBytes"], 10u64 * 1024 * 1024 * 1024);
    let done = until(&sync, |s| s["state"] == "upToDate").await;
    assert_eq!(done["downloaded"], 6);
    assert_eq!(done["total"], 6);
    assert_eq!(done["totalExact"], true);
    assert_eq!(done["failed"], 0);
    assert!(done["bytesUsed"].as_u64().unwrap() > 0);
    assert!(done["lastSyncedAt"].as_i64().unwrap() > 0);
    // The newest message (in a folder listed last) is fetched first, and the
    // large one is read part by part before falling back to the whole.
    let log = peer.log();
    let bodies: Vec<&String> = log
        .iter()
        .filter(|l| l.contains("BODY.PEEK[]") || l.contains("BODYSTRUCTURE"))
        .collect();
    assert_eq!(
        bodies[0],
        "UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE)"
    );
    assert_eq!(
        bodies[1],
        "UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])"
    );
    assert!(
        !log.iter()
            .any(|l| l.contains("BODY[") && !l.contains("PEEK"))
    );
    // Progress was announced, with increasing sequence numbers.
    let mut sequences = Vec::new();
    while let Ok(event) = events.try_recv() {
        assert_eq!(event["method"], "offline.progress");
        sequences.push(event["params"]["sequence"].as_u64().unwrap());
    }
    assert!(sequences.len() >= 2);
    assert!(sequences.windows(2).all(|w| w[0] < w[1]));
    sync.shutdown().await;

    // Quit, lose the network, relaunch.
    peer.close();
    let connections = peer.connections();
    let relaunched = fixture.sync(&peer, quick());
    relaunched
        .call(
            "offline.environment",
            &json!({"online":false,"metered":false}),
        )
        .await
        .unwrap();
    let waiting = until(&relaunched, |s| s["state"] == "waiting").await;
    assert_eq!(waiting["reason"], "offline");
    assert_eq!(waiting["downloaded"], 6);
    let inbox = list(&relaunched, "folder:INBOX", "").await;
    assert_eq!(
        subjects(&inbox),
        ["Note 2 garden party", "Note 1 quarterly budget"]
    );
    assert_eq!(inbox["total"], 2);
    assert_eq!(inbox["nextCursor"], "");
    assert_eq!(
        subjects(&list(&relaunched, "folder:\\Sent", "").await),
        ["Note 3 re budget", "Note 4 travel plans"]
    );
    assert_eq!(
        subjects(&list(&relaunched, "folder:\"Archive/2025\"", "").await),
        ["Note 5 annual report", "Note 6 old receipt"]
    );
    // Every folder at once, then search: words as prefixes, fields, dates.
    let all = list(&relaunched, "search:ALL", "").await;
    assert_eq!(all["total"], 6);
    assert_eq!(subjects(&all)[0], "Note 5 annual report");
    assert_eq!(
        subjects(&list(&relaunched, "search:ALL", "budg").await),
        ["Note 3 re budget", "Note 1 quarterly budget"]
    );
    assert_eq!(
        subjects(&list(&relaunched, "folder:INBOX", "budget").await),
        ["Note 1 quarterly budget"]
    );
    assert_eq!(
        subjects(&list(&relaunched, "search:ALL", "from:sender4").await),
        ["Note 4 travel plans"]
    );
    assert_eq!(
        subjects(&list(&relaunched, "search:ALL", "\"garden party\"").await),
        ["Note 2 garden party"]
    );
    assert_eq!(
        subjects(&list(&relaunched, "search:ALL", "before:2026-05-30").await),
        ["Note 4 travel plans", "Note 6 old receipt"]
    );
    assert_eq!(
        subjects(&list(&relaunched, "search:ALL", "after:2026-06-03 is:unread").await),
        ["Note 5 annual report", "Note 2 garden party"]
    );
    assert_eq!(
        list(&relaunched, "folder:INBOX UNSEEN", "").await["total"],
        2
    );
    assert_eq!(
        relaunched
            .call(
                "offline.list",
                &json!({"accountId":ACCOUNT,"mailbox":"folder:INBOX SINCE 1-Jan-2026"})
            )
            .await,
        Err("offline_query_unsupported")
    );
    // The reader's copy of each message, without a single connection.
    let id = inbox["messages"][0]["id"].as_str().unwrap().to_owned();
    let resource = relaunched.resource(ACCOUNT, &id).await.unwrap();
    assert_eq!(resource["id"], id);
    assert!(
        crate::message::content::prepare(&resource, 0).unwrap()["body"]["text"]
            .as_str()
            .unwrap()
            .contains("garden party")
    );
    assert!(relaunched.resource(ACCOUNT, "100.99:INBOX").await.is_none());
    assert!(
        relaunched
            .resource("imap:stranger@example.invalid", &id)
            .await
            .is_none()
    );
    assert_eq!(peer.connections(), connections);
    relaunched.shutdown().await;
}

#[tokio::test]
async fn pages_follow_a_stable_keyset_and_refuse_another_querys_cursor() {
    let fixture = Fixture::new("paging");
    let peer = Peer::start(vec![("INBOX", "")]).await;
    // Equal dates: the id breaks the tie, so no page repeats or skips one.
    for n in 0..7 {
        peer.add("INBOX", message(n, BASE + (n as i64 / 3) * DAY, "page", 0));
    }
    let sync = fixture.sync(&peer, quick());
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    until(&sync, |s| s["state"] == "upToDate").await;
    let mut seen = Vec::new();
    let mut cursor = String::new();
    loop {
        let page = sync
            .call(
                "offline.list",
                &json!({"accountId":ACCOUNT,"mailbox":"folder:INBOX","cursor":cursor,"limit":3}),
            )
            .await
            .unwrap();
        assert_eq!(page["total"], 7);
        for m in page["messages"].as_array().unwrap() {
            seen.push(m["id"].as_str().unwrap().to_owned());
        }
        cursor = page["nextCursor"].as_str().unwrap().to_owned();
        if cursor.is_empty() {
            break;
        }
        assert_eq!(
            sync.call(
                "offline.list",
                &json!({"accountId":ACCOUNT,"mailbox":"search:ALL","cursor":cursor}),
            )
            .await,
            Err("invalid_params")
        );
    }
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(seen.len(), 7);
    assert_eq!(unique.len(), 7);
    sync.shutdown().await;
}

#[tokio::test]
async fn a_restart_resumes_where_the_last_run_stopped() {
    let fixture = Fixture::new("restart");
    let peer = three_folders().await;
    peer.hold(true);
    let sync = fixture.sync(&peer, quick());
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    until_log(&peer, |l| l.contains("BODY.PEEK[]")).await;
    let before = status(&sync).await;
    assert_eq!(before["total"], 6);
    assert_eq!(before["totalExact"], true);
    assert!(before["downloaded"].as_u64().unwrap() < 6);
    // Quit mid-download: the held fetch is abandoned.
    sync.shutdown().await;
    peer.hold(false);
    let relaunched = fixture.sync(&peer, quick());
    // Any request resumes kept accounts.
    relaunched.start();
    let done = until(&relaunched, |s| s["state"] == "upToDate").await;
    assert_eq!(done["downloaded"], 6);
    assert_eq!(done["enabled"], true);
    relaunched.shutdown().await;
}

#[tokio::test]
async fn reconciliation_follows_new_mail_expunges_moves_and_a_new_uidvalidity() {
    let fixture = Fixture::new("reconcile");
    let peer = three_folders().await;
    let mut timing = quick();
    timing.reconcile = Duration::from_millis(300);
    let sync = fixture.sync(&peer, timing);
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    until(&sync, |s| s["state"] == "upToDate" && s["downloaded"] == 6).await;
    let sent_before = list(&sync, "folder:\\Sent", "").await;
    // New mail, an expunge, a move to another folder, and a renumbered folder.
    peer.add("INBOX", message(7, BASE + 9 * DAY, "fresh arrival", 0));
    peer.expunge("INBOX", 1);
    let moved = peer.expunge("INBOX", 2);
    peer.add("Archive/2025", moved);
    peer.renumber("Sent");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let inbox = subjects(&list(&sync, "folder:INBOX", "").await);
        let archive = subjects(&list(&sync, "folder:\"Archive/2025\"", "").await);
        let sent = list(&sync, "folder:\\Sent", "").await;
        let renumbered = sent["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["id"].as_str().unwrap().starts_with("1101."));
        if inbox == ["Note 7 fresh arrival"]
            && archive.contains(&"Note 2 garden party".to_owned())
            && renumbered
            && sent["total"] == 2
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "never reconciled: {inbox:?} {archive:?} {sent}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        sent_before["messages"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("101.")
    );
    let done = until(&sync, |s| s["state"] == "upToDate" && s["downloaded"] == 6).await;
    assert_eq!(done["total"], 6);
    sync.shutdown().await;
}

#[tokio::test]
async fn removing_mid_fetch_stops_the_download_and_deletes_everything() {
    let fixture = Fixture::new("remove");
    let peer = three_folders().await;
    peer.hold(true);
    let sync = fixture.sync(&peer, quick());
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    until_log(&peer, |l| l.contains("BODY.PEEK[]")).await;
    assert!(fixture.store_dir().join("mail.sqlite3").exists());
    let started = Instant::now();
    assert_eq!(
        sync.call("offline.remove", &json!({"accountId":ACCOUNT}))
            .await
            .unwrap(),
        json!({"removed":true})
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!fixture.store_dir().exists());
    // The fetch it abandoned can answer now; nothing is written again.
    peer.hold(false);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!fixture.store_dir().exists());
    let after = status(&sync).await;
    assert_eq!(after["state"], "disabled");
    assert_eq!(after["enabled"], false);
    assert_eq!(after["downloaded"], 0);
    assert_eq!(
        list(&sync, "folder:INBOX", "").await,
        json!({"messages":[],"nextCursor":"","total":0})
    );
    sync.shutdown().await;
}

#[tokio::test]
async fn signing_out_mid_fetch_withdraws_the_store_even_across_a_restart() {
    let fixture = Fixture::new("signout");
    let peer = three_folders().await;
    let sync = fixture.sync(&peer, quick());
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    until(&sync, |s| s["state"] == "upToDate").await;
    let id = list(&sync, "folder:INBOX", "").await["messages"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // A new message is being fetched when the account signs out.
    peer.hold(true);
    let late = peer.add("INBOX", message(9, BASE + 10 * DAY, "late", 0));
    sync.call("offline.resume", &json!({"accountId":ACCOUNT}))
        .await
        .unwrap();
    let held = format!("UID FETCH {late} (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])");
    until_log(&peer, |l| l == held).await;
    // Keep a copy of the files, as if deleting them had failed.
    let saved = fixture.root.join("saved");
    std::fs::create_dir_all(&saved).unwrap();
    sync.inner()
        .with_store(&sync.inner().account(ACCOUNT), None, |store| {
            store.set_meta("checkpoint", "x")
        })
        .await
        .unwrap();
    for name in crate::cache::offline::FILES {
        let _ = std::fs::copy(fixture.store_dir().join(name), saved.join(name));
    }
    sync.forget(ACCOUNT).await.unwrap();
    assert!(sync.resource(ACCOUNT, &id).await.is_none());
    sync.shutdown().await;
    peer.hold(false);
    // The files come back (a failed delete); the withdrawn epoch keeps them
    // from ever being served, and the next start deletes them.
    std::fs::create_dir_all(fixture.store_dir()).unwrap();
    for name in crate::cache::offline::FILES {
        let _ = std::fs::copy(saved.join(name), fixture.store_dir().join(name));
    }
    let relaunched = fixture.sync(&peer, quick());
    assert!(relaunched.resource(ACCOUNT, &id).await.is_none());
    assert_eq!(list(&relaunched, "folder:INBOX", "").await["total"], 0);
    let deadline = Instant::now() + Duration::from_secs(10);
    while fixture.store_dir().exists() {
        assert!(
            Instant::now() < deadline,
            "the orphaned store was not deleted"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Enabling again starts a new store, never the old one.
    relaunched
        .call(
            "offline.configure",
            &json!({"accountId":ACCOUNT,"enabled":true}),
        )
        .await
        .unwrap();
    until(&relaunched, |s| s["state"] == "upToDate").await;
    assert_eq!(
        relaunched
            .inner()
            .with_store(&relaunched.inner().account(ACCOUNT), None, |store| store
                .meta("checkpoint"))
            .await
            .unwrap(),
        None
    );
    relaunched.shutdown().await;
}

#[tokio::test]
async fn pause_network_and_metered_conditions_wait_and_resume() {
    let fixture = Fixture::new("conditions");
    let peer = three_folders().await;
    let sync = fixture.sync(&peer, quick());
    sync.call(
        "offline.environment",
        &json!({"online":true,"metered":true}),
    )
    .await
    .unwrap();
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    let metered = until(&sync, |s| s["state"] == "waiting").await;
    assert_eq!(metered["reason"], "metered");
    assert_eq!(peer.connections(), 0);
    let paused = sync
        .call("offline.pause", &json!({"accountId":ACCOUNT}))
        .await
        .unwrap();
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["reason"], "manual");
    // A manual pause outlasts the network coming back.
    sync.call(
        "offline.environment",
        &json!({"online":true,"metered":false}),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(status(&sync).await["state"], "paused");
    assert_eq!(peer.connections(), 0);
    sync.call("offline.resume", &json!({"accountId":ACCOUNT}))
        .await
        .unwrap();
    until(&sync, |s| s["state"] == "upToDate" && s["downloaded"] == 6).await;
    // Turning it off keeps what was downloaded.
    let off = sync
        .call(
            "offline.configure",
            &json!({"accountId":ACCOUNT,"enabled":false}),
        )
        .await
        .unwrap();
    assert_eq!(off["state"], "disabled");
    assert_eq!(off["downloaded"], 6);
    assert_eq!(list(&sync, "search:ALL", "").await["total"], 6);
    sync.shutdown().await;
}

#[tokio::test]
async fn the_storage_limit_pauses_before_it_is_exceeded() {
    let fixture = Fixture::new("budget");
    let peer = Peer::start(vec![("INBOX", "")]).await;
    for n in 0..6 {
        peer.add(
            "INBOX",
            message(n, BASE + n as i64 * DAY, "sizable", 300_000),
        );
    }
    let sync = fixture.sync(&peer, quick());
    let budget = 1024 * 1024 + 512 * 1024;
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true,"budgetBytes":budget}),
    )
    .await
    .unwrap();
    let blocked = until(&sync, |s| s["state"] == "paused").await;
    assert_eq!(blocked["reason"], "budget");
    assert!(blocked["bytesUsed"].as_u64().unwrap() <= budget);
    assert!(blocked["downloaded"].as_u64().unwrap() < 6);
    // A larger limit lets it finish.
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true,"budgetBytes":64u64 * 1024 * 1024}),
    )
    .await
    .unwrap();
    until(&sync, |s| s["state"] == "upToDate" && s["downloaded"] == 6).await;
    sync.shutdown().await;
}

#[tokio::test]
async fn a_failed_sign_in_waits_for_the_user_and_a_failed_message_for_retry() {
    let fixture = Fixture::new("attention");
    let peer = three_folders().await;
    let params = peer.params();
    let refuse = Arc::new(AtomicBool::new(true));
    let sync = OfflineSync::with(
        Some(Root::new(fixture.root.clone())),
        {
            let refuse = refuse.clone();
            Arc::new(move |_| {
                let params = params.clone();
                let refuse = refuse.load(Ordering::SeqCst);
                Box::pin(async move {
                    if refuse {
                        Err("auth_signed_out")
                    } else {
                        Ok(params)
                    }
                })
            })
        },
        Arc::new(|| Ok(vec![(ACCOUNT.to_owned(), "imap".to_owned())])),
        quick(),
    );
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    let attention = until(&sync, |s| s["state"] == "needsAttention").await;
    assert_eq!(attention["reason"], "signIn");
    refuse.store(false, Ordering::SeqCst);
    sync.call("offline.retry", &json!({"accountId":ACCOUNT}))
        .await
        .unwrap();
    until(&sync, |s| s["state"] == "upToDate" && s["downloaded"] == 6).await;
    sync.shutdown().await;
}

#[tokio::test]
async fn a_ten_thousand_message_folder_is_inventoried_in_bounded_windows() {
    let fixture = Fixture::new("inventory");
    let peer = Peer::start(vec![("INBOX", "")]).await;
    {
        let mut model = peer.model.lock().unwrap();
        let folder = &mut model.folders[0];
        // Sparse UIDs, dates unrelated to UID order.
        for n in 0..10_000u32 {
            let uid = 1 + n * 3;
            let date = BASE + ((n as i64 * 7919) % 10_000) * 60_000;
            folder.messages.insert(
                uid,
                Message {
                    date,
                    flags: vec!["\\Seen"],
                    raw: format!("Subject: n{n}\r\n\r\nx\r\n").into_bytes(),
                },
            );
        }
        folder.next = 30_001;
    }
    peer.hold(true);
    let sync = fixture.sync(&peer, quick());
    sync.call(
        "offline.configure",
        &json!({"accountId":ACCOUNT,"enabled":true}),
    )
    .await
    .unwrap();
    until_log(&peer, |l| l.contains("BODY.PEEK[]")).await;
    let counted = status(&sync).await;
    assert_eq!(counted["total"], 10_000);
    assert_eq!(counted["totalExact"], true);
    let windows: Vec<String> = peer
        .log()
        .into_iter()
        .filter(|l| l.ends_with("(UID FLAGS INTERNALDATE RFC822.SIZE)"))
        .collect();
    // Three windows of at most 4 096 UIDs, each named by a range.
    assert_eq!(
        windows,
        [
            "UID FETCH 1:12286 (UID FLAGS INTERNALDATE RFC822.SIZE)",
            "UID FETCH 12289:24574 (UID FLAGS INTERNALDATE RFC822.SIZE)",
            "UID FETCH 24577:29998 (UID FLAGS INTERNALDATE RFC822.SIZE)",
        ]
    );
    // The first download is the newest message, read from a bounded batch.
    let first = peer
        .log()
        .into_iter()
        .find(|l| l.contains("BODY.PEEK[]"))
        .unwrap();
    let uids: Vec<u32> = first
        .trim_start_matches("UID FETCH ")
        .split(' ')
        .next()
        .unwrap()
        .split(',')
        .map(|u| u.parse().unwrap())
        .collect();
    assert!(uids.len() <= 25);
    let newest = peer.model.lock().unwrap().folders[0]
        .messages
        .iter()
        .max_by_key(|(uid, m)| (m.date, **uid))
        .map(|(uid, _)| *uid)
        .unwrap();
    assert_eq!(uids[0], newest);
    let pending = sync
        .inner()
        .with_store(&sync.inner().account(ACCOUNT), None, |store| {
            store.pending(64)
        })
        .await
        .unwrap();
    assert_eq!(pending.len(), 64);
    assert!(pending.windows(2).all(|w| w[0].id != w[1].id));
    sync.call("offline.remove", &json!({"accountId":ACCOUNT}))
        .await
        .unwrap();
    peer.hold(false);
    sync.shutdown().await;
}

#[test]
fn search_text_quotes_every_term_and_reads_filters() {
    let filter =
        parse_text("from:ada is:unread \"two words\" plain* OR -x before:2026-01-02").unwrap();
    assert_eq!(filter.unread, Some(true));
    assert_eq!(
        filter.before,
        Some(
            chrono::NaiveDate::from_ymd_opt(2026, 1, 2)
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .timestamp_millis()
        )
    );
    assert_eq!(
        filter.text.as_deref(),
        Some("sender : \"ada\"* AND \"two words\" AND \"plain*\"* AND \"OR\"* AND \"-x\"*")
    );
    assert_eq!(parse_text("is:spam"), Err("offline_query_unsupported"));
    assert_eq!(
        parse_text("before:yesterday"),
        Err("offline_query_unsupported")
    );
    assert_eq!(parse_text("   ").unwrap(), Filter::default());
}

#[tokio::test]
async fn forgetting_an_account_that_kept_nothing_writes_and_announces_nothing() {
    let fixture = Fixture::new("untouched");
    let peer = Peer::start(vec![("INBOX", "")]).await;
    let sync = fixture.sync(&peer, quick());
    let mut events = sync.subscribe();
    sync.forget("gmail:other@example.invalid").await.unwrap();
    assert!(!fixture.root.join("omamail").exists());
    assert!(events.try_recv().is_err());
}
