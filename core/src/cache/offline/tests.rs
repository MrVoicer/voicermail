use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "omamail-offline-store-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn root(&self) -> Root {
        Root::new(self.0.clone())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const ACCOUNT: &str = "imap:Keeper@Example.invalid";

fn inbox() -> MailboxRow {
    MailboxRow {
        name: "INBOX".into(),
        display: "INBOX".into(),
        delimiter: "/".into(),
        roles: vec!["\\inbox".into()],
        validity: None,
        uid_next: None,
        inventoried: false,
    }
}

fn entry(uid: u32, date: i64) -> Entry {
    Entry {
        id: format!("7.{uid}:INBOX"),
        uid,
        date,
        size: 100,
        labels: vec!["UNREAD".into(), "INBOX".into()],
    }
}

fn resource(uid: u32, subject: &str, text: &str) -> serde_json::Value {
    let raw = format!(
        "From: Ada <ada@example.invalid>\r\nTo: Bo <bo@example.invalid>\r\nSubject: {subject}\r\nContent-Type: text/plain\r\n\r\n{text}\r\n"
    );
    let payload = crate::message::parse_up_to(raw.as_bytes(), 1 << 20).unwrap();
    json!({"id":format!("7.{uid}:INBOX"),"threadId":format!("7.{uid}:INBOX"),"labelIds":["UNREAD"],"internalDate":uid as i64,"sizeEstimate":raw.len(),"snippet":text,"payload":payload})
}

fn filled(root: &Root, count: u32) -> Store {
    let mut store = Store::open(root, ACCOUNT, "epoch-1").unwrap();
    store.set_mailboxes(&[inbox()]).unwrap();
    store.set_validity("INBOX", 7).unwrap();
    let scan = store.begin_scan("INBOX").unwrap();
    // Three messages share each date: the id orders them.
    let entries: Vec<Entry> = (1..=count)
        .map(|uid| entry(uid, (uid / 3) as i64))
        .collect();
    store.record("INBOX", scan, &entries).unwrap();
    store.finish_scan("INBOX", scan, Some(count + 1)).unwrap();
    for uid in 1..=count {
        let kept = keep(&resource(uid, &format!("Subject {uid}"), "hello world")).unwrap();
        assert!(store.commit(&kept).unwrap());
    }
    store
}

#[test]
fn the_store_and_its_sidecars_are_owner_only() {
    let temp = Temp::new("modes");
    let root = temp.root();
    let store = filled(&root, 2);
    let path = root.database_path(ACCOUNT);
    let dir = path.parent().unwrap();
    assert_eq!(
        std::fs::metadata(dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    for name in FILES {
        let file = dir.join(name);
        assert!(file.exists(), "{name} missing");
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600,
            "{name}"
        );
    }
    // The directory is named by a digest, never by the address.
    assert!(!dir.to_string_lossy().contains("example"));
    drop(store);
}

#[test]
fn a_store_written_under_another_epoch_or_account_is_refused() {
    let temp = Temp::new("epoch");
    let root = temp.root();
    drop(filled(&root, 1));
    assert_eq!(
        Store::open(&root, ACCOUNT, "epoch-2").err(),
        Some("offline_store_stale")
    );
    // The same account, spelled differently, is the same store.
    assert!(Store::open(&root, &ACCOUNT.to_uppercase(), "epoch-1").is_ok());
    root.remove(ACCOUNT).unwrap();
    assert!(!root.database_path(ACCOUNT).parent().unwrap().exists());
    let fresh = Store::open(&root, ACCOUNT, "epoch-2").unwrap();
    assert_eq!(fresh.counts().unwrap(), Counts::default());
}

#[test]
fn keyset_pages_never_repeat_or_skip_a_message() {
    let temp = Temp::new("keyset");
    let root = temp.root();
    let store = filled(&root, 10);
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let (rows, next, total) = store.list(&Filter::default(), after.clone(), 4).unwrap();
        assert_eq!(total, 10);
        seen.extend(rows.iter().map(|r| r["id"].as_str().unwrap().to_owned()));
        match next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    let mut expected: Vec<(i64, String)> = (1..=10u32)
        .map(|uid| ((uid / 3) as i64, format!("7.{uid}:INBOX")))
        .collect();
    expected.sort_by(|a, b| b.cmp(a));
    assert_eq!(
        seen,
        expected.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
    );
}

#[test]
fn search_flags_failures_and_removal_keep_the_index_in_step() {
    let temp = Temp::new("search");
    let root = temp.root();
    let mut store = Store::open(&root, ACCOUNT, "epoch-1").unwrap();
    store.set_mailboxes(&[inbox()]).unwrap();
    store.set_validity("INBOX", 7).unwrap();
    let scan = store.begin_scan("INBOX").unwrap();
    store
        .record("INBOX", scan, &[entry(1, 10), entry(2, 20), entry(3, 30)])
        .unwrap();
    store.finish_scan("INBOX", scan, Some(4)).unwrap();
    assert_eq!(store.pending(10).unwrap().len(), 3);
    assert_eq!(store.pending(10).unwrap()[0].id, "7.3:INBOX");
    store
        .commit(&keep(&resource(1, "Invoice Ölgaard", "pay by friday")).unwrap())
        .unwrap();
    store
        .commit(&keep(&resource(2, "Lunch", "the invoice is attached")).unwrap())
        .unwrap();
    store.fail("7.3:INBOX", "invalid_message").unwrap();
    let counts = store.counts().unwrap();
    assert_eq!(
        (counts.total, counts.downloaded, counts.failed, counts.exact),
        (3, 2, 1, true)
    );
    let text = |q: &str| Filter {
        text: Some(q.into()),
        ..Default::default()
    };
    let ids = |store: &Store, filter: &Filter| {
        store
            .list(filter, None, 10)
            .unwrap()
            .0
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&store, &text("\"invoice\"*")),
        ["7.2:INBOX", "7.1:INBOX"]
    );
    assert_eq!(ids(&store, &text("subject : \"invoice\"*")), ["7.1:INBOX"]);
    // Diacritics fold.
    assert_eq!(ids(&store, &text("\"olgaard\"")), ["7.1:INBOX"]);
    // A later pass reads the message as seen and starred.
    let scan = store.begin_scan("INBOX").unwrap();
    let mut read = entry(1, 10);
    read.labels = vec!["STARRED".into(), "INBOX".into()];
    store.record("INBOX", scan, &[read, entry(3, 30)]).unwrap();
    // Not yet complete: nothing is removed.
    assert_eq!(store.counts().unwrap().total, 3);
    store.finish_scan("INBOX", scan, Some(4)).unwrap();
    // Message 2 was not observed by the complete pass: it is gone, with its
    // resource and its index entry.
    assert_eq!(store.counts().unwrap().total, 2);
    assert!(store.resource("7.2:INBOX").unwrap().is_none());
    assert_eq!(ids(&store, &text("\"invoice\"*")), ["7.1:INBOX"]);
    let starred = Filter {
        starred: Some(true),
        unread: Some(false),
        ..Default::default()
    };
    assert_eq!(ids(&store, &starred), ["7.1:INBOX"]);
    assert_eq!(
        store.resource("7.1:INBOX").unwrap().unwrap()["labelIds"],
        json!(["STARRED", "INBOX"])
    );
    // A failed message is retried on request.
    assert_eq!(store.retry().unwrap(), 1);
    assert_eq!(store.pending(10).unwrap()[0].id, "7.3:INBOX");
    // A new UIDVALIDITY drops everything recorded under the old one.
    store.reset_mailbox("INBOX", 8).unwrap();
    assert_eq!(store.counts().unwrap().total, 0);
    assert!(!store.counts().unwrap().exact);
    // A folder the server stopped listing goes with its mail.
    store.set_mailboxes(&[]).unwrap();
    assert!(store.mailboxes().unwrap().is_empty());
}

#[test]
fn the_registry_round_trips_and_never_names_a_path_from_an_address() {
    let temp = Temp::new("registry");
    let root = temp.root();
    assert!(root.load().unwrap().is_empty());
    let mut accounts = BTreeMap::new();
    let mut settings = Settings::new();
    settings.enabled = true;
    accounts.insert(ACCOUNT.to_lowercase(), settings.clone());
    root.save(&accounts).unwrap();
    assert_eq!(root.load().unwrap(), accounts);
    let registry = temp.0.join("omamail/offline/accounts.json");
    assert_eq!(
        std::fs::metadata(registry).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_ne!(Settings::new().epoch, settings.epoch);
    drop(filled(&root, 1));
    assert_eq!(root.directories().unwrap(), [account_directory(ACCOUNT)]);
    root.remove_directory(&account_directory(ACCOUNT)).unwrap();
    assert!(root.directories().unwrap().is_empty());
}
