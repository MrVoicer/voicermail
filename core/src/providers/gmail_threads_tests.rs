use super::*;

fn message(id: &str, date: i64, from: &str, labels: &[&str]) -> Value {
    json!({
        "id": id,
        "threadId": "t1",
        "labelIds": labels,
        "snippet": format!("snippet {id}"),
        "internalDate": date.to_string(),
        "sizeEstimate": 100,
        "payload": {"mimeType":"text/plain","headers":[
            {"name":"From","value":from},
            {"name":"To","value":"me@example.com"},
            {"name":"Subject","value":"Deployment schedule"},
            {"name":"Message-ID","value":format!("<{id}@example.com>")}
        ]}
    })
}

fn thread(messages: Vec<Value>) -> Value {
    json!({"id":"t1","historyId":"1","messages":messages})
}

const NOW: i64 = 1_700_000_100_000;

#[test]
fn representative_is_the_newest_eligible_member_and_members_are_chronological() {
    // Out of order on purpose: chronology is decided here, not by Gmail.
    let row = conversation(
        &thread(vec![
            message(
                "m3",
                1_700_000_003_000,
                "Ada <ada@example.com>",
                &["INBOX", "STARRED"],
            ),
            message("m1", 1_700_000_001_000, "ada@example.com", &["INBOX"]),
            message("d1", 1_700_000_009_000, "Me <me@example.com>", &["DRAFT"]),
            message("m2", 1_700_000_002_000, "Me <me@example.com>", &["SENT"]),
            message(
                "x1",
                1_700_000_008_000,
                "Spammer <s@example.com>",
                &["SPAM", "UNREAD"],
            ),
            message(
                "x2",
                1_700_000_007_000,
                "Grace <grace@example.com>",
                &["TRASH", "UNREAD"],
            ),
            message(
                "m4",
                1_700_000_004_000,
                "Grace <grace@example.com>",
                &["INBOX", "UNREAD"],
            ),
        ]),
        included_mailboxes("in:inbox"),
        NOW,
    )
    .unwrap()
    .unwrap();
    assert_eq!(row["id"], "m4");
    assert_eq!(row["threadId"], "t1");
    assert_eq!(row["snippet"], "snippet m4");
    let block = &row["thread"];
    assert_eq!(block["id"], "t1");
    assert_eq!(block["memberIds"], json!(["m1", "m2", "m3", "m4"]));
    assert_eq!(block["count"], 4);
    assert_eq!(block["drafts"], json!(["d1"]));
    assert_eq!(block["complete"], true);
    // Unread and starred come from any eligible member, never an excluded one.
    assert_eq!(block["unread"], true);
    assert_eq!(block["flagged"], true);
    assert_eq!(row["unread"], true);
    assert_eq!(row["starred"], true);
    // Distinct by address, first appearance order, a later name filling in.
    assert_eq!(
        block["participants"],
        json!([
            {"name":"Ada","email":"ada@example.com"},
            {"name":"Me","email":"me@example.com"},
            {"name":"Grace","email":"grace@example.com"}
        ])
    );
    let members = block["members"].as_array().unwrap();
    assert_eq!(members.len(), 4);
    assert_eq!(
        members[1],
        json!({"id":"m2","from":{"name":"Me","email":"me@example.com"},"subject":"Deployment schedule",
            "snippet":"snippet m2","dateMs":1_700_000_002_000i64,"unread":false,"starred":false,
            "isSent":true,"isDraft":false,"labelIds":["SENT"]})
    );
}

#[test]
fn trash_and_spam_members_count_only_in_a_listing_of_that_mailbox() {
    let messages = || {
        thread(vec![
            message("m1", 1_000, "a@example.com", &["INBOX"]),
            message("t1m", 2_000, "b@example.com", &["TRASH", "UNREAD"]),
            message("s1m", 3_000, "c@example.com", &["SPAM"]),
        ])
    };
    let ids = |query: &str| {
        conversation(&messages(), included_mailboxes(query), NOW)
            .unwrap()
            .unwrap()["thread"]["memberIds"]
            .clone()
    };
    assert_eq!(ids("in:inbox"), json!(["m1"]));
    assert_eq!(ids(""), json!(["m1"]));
    assert_eq!(ids("in:trash"), json!(["m1", "t1m"]));
    assert_eq!(ids("label:SPAM"), json!(["m1", "s1m"]));
    assert_eq!(ids("in:anywhere"), json!(["m1", "t1m", "s1m"]));
    assert_eq!(ids("in:anywhere -in:spam -in:trash"), json!(["m1"]));
    let trash = conversation(&messages(), included_mailboxes("in:trash"), NOW)
        .unwrap()
        .unwrap();
    assert_eq!(trash["id"], "t1m");
    assert_eq!(trash["thread"]["unread"], true);
}

#[test]
fn draft_only_and_wholly_excluded_conversations() {
    let drafts = conversation(
        &thread(vec![message("d1", 1_000, "me@example.com", &["DRAFT"])]),
        included_mailboxes("is:draft"),
        NOW,
    )
    .unwrap()
    .unwrap();
    // A row, but nothing a conversation action may target.
    assert_eq!(drafts["id"], "d1");
    assert_eq!(drafts["isDraft"], true);
    assert_eq!(drafts["thread"]["count"], 0);
    assert_eq!(drafts["thread"]["memberIds"], json!([]));
    assert_eq!(drafts["thread"]["drafts"], json!(["d1"]));
    assert_eq!(
        conversation(
            &thread(vec![message("m1", 1_000, "a@example.com", &["TRASH"])]),
            included_mailboxes("in:inbox"),
            NOW
        ),
        Ok(None)
    );
    // A trashed draft is not offered either.
    let row = conversation(
        &thread(vec![
            message("m1", 1_000, "a@example.com", &["INBOX"]),
            message("d1", 2_000, "me@example.com", &["DRAFT", "TRASH"]),
        ]),
        included_mailboxes("in:inbox"),
        NOW,
    )
    .unwrap()
    .unwrap();
    assert_eq!(row["thread"]["drafts"], json!([]));
}

#[test]
fn malformed_threads_are_refused() {
    let include = included_mailboxes("");
    for bad in [
        json!({"id":"t1"}),
        json!({"id":"t1","messages":[]}),
        json!({"id":"","messages":[message("m1", 1, "a@example.com", &[])]}),
        json!({"id":"t1","messages":[{"labelIds":[]}]}),
    ] {
        assert_eq!(
            conversation(&bad, include, NOW),
            Err("gmail_invalid_response")
        );
    }
    // The same message named twice is one member.
    let row = conversation(
        &thread(vec![
            message("m1", 1, "a@example.com", &[]),
            message("m1", 1, "a@example.com", &[]),
        ]),
        include,
        NOW,
    )
    .unwrap()
    .unwrap();
    assert_eq!(row["thread"]["memberIds"], json!(["m1"]));
}

mod http {
    use super::super::super::{Session, gmail_http};
    use super::*;
    use std::{
        collections::HashMap,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    const ACCOUNT: &str = "reader@example.com";

    /// A loopback Google: the token endpoint, `messages.list`, and one
    /// `threads.get` per thread id, each answered after `delay`.
    struct Peer {
        origin: String,
        requests: Arc<Mutex<Vec<String>>>,
        in_flight: Arc<AtomicUsize>,
        most_in_flight: Arc<AtomicUsize>,
        task: tokio::task::JoinHandle<()>,
    }
    impl Drop for Peer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }
    impl Peer {
        fn targets(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
        fn thread_gets(&self) -> usize {
            self.targets()
                .iter()
                .filter(|t| t.starts_with("/gmail/v1/users/me/threads/"))
                .count()
        }
    }

    async fn peer(list: Value, threads: HashMap<String, Value>, delay: Duration) -> Peer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let most_in_flight = Arc::new(AtomicUsize::new(0));
        let (seen, now, most) = (requests.clone(), in_flight.clone(), most_in_flight.clone());
        let threads = Arc::new(threads);
        let task = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (seen, now, most, threads, list) = (
                    seen.clone(),
                    now.clone(),
                    most.clone(),
                    threads.clone(),
                    list.clone(),
                );
                tokio::spawn(async move {
                    loop {
                        let mut head = Vec::new();
                        while !head.ends_with(b"\r\n\r\n") {
                            let Ok(byte) = stream.read_u8().await else {
                                return;
                            };
                            head.push(byte);
                        }
                        let head = String::from_utf8(head).unwrap();
                        let length = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        let mut body = vec![0; length];
                        if stream.read_exact(&mut body).await.is_err() {
                            return;
                        }
                        let target = head.split(' ').nth(1).unwrap().to_owned();
                        seen.lock().unwrap().push(target.clone());
                        let path = target.split('?').next().unwrap();
                        let answer = if path == "/token" {
                            json!({"access_token":"synthetic-access-token","expires_in":3600})
                        } else if path == "/gmail/v1/users/me/messages" {
                            list.clone()
                        } else {
                            let id = path.rsplit('/').next().unwrap();
                            let current = now.fetch_add(1, Ordering::SeqCst) + 1;
                            most.fetch_max(current, Ordering::SeqCst);
                            tokio::time::sleep(delay).await;
                            now.fetch_sub(1, Ordering::SeqCst);
                            threads[id].clone()
                        };
                        let body = answer.to_string();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(response.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        Peer {
            origin,
            requests,
            in_flight,
            most_in_flight,
            task,
        }
    }

    struct Fixture {
        _accounts: crate::mail::tests::AccountFixture,
        _credential: crate::credentials::tests::StoreOverride,
    }

    fn fixture() -> Fixture {
        let accounts = crate::mail::tests::account_fixture(json!({"version":1,"activeId":ACCOUNT,
            "accounts":[{"provider":"gmail","email":ACCOUNT}]}));
        let config = crate::platform::private_fs::directories(
            &accounts.config,
            &[crate::platform::dirs::APP_DIRECTORY],
            true,
        )
        .unwrap()
        .unwrap();
        crate::platform::private_fs::atomic_replace(
            &config,
            "credentials.json",
            json!({"installed":{"client_id":"123-threads.apps.googleusercontent.com",
                "client_secret":"synthetic-client-secret"}})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let credential = crate::credentials::tests::isolated_store(
            crate::credentials::tests::SingleCredential {
                key: crate::credentials::CredentialKey {
                    provider: "gmail".into(),
                    account_id: ACCOUNT.into(),
                    kind: crate::credentials::CredentialKind::GoogleRefreshToken {
                        client_id: "123-threads.apps.googleusercontent.com".into(),
                    },
                },
                secret: crate::credentials::Secret::new(b"synthetic-refresh-token".to_vec())
                    .unwrap(),
            },
        );
        Fixture {
            _accounts: accounts,
            _credential: credential,
        }
    }

    fn listing(count: usize) -> (Value, HashMap<String, Value>) {
        let mut threads = HashMap::new();
        let mut listed = Vec::new();
        for n in 0..count {
            let id = format!("t{n}");
            // messages.list, newest first: the reply, then the first message
            // of the same conversation, which is answered once.
            listed.push(json!({"id":format!("{id}b"),"threadId":id}));
            listed.push(json!({"id":format!("{id}a"),"threadId":id}));
            let base = 1_700_000_000_000i64 - n as i64 * 10_000;
            let mut first = message(&format!("{id}a"), base, "Ada <ada@example.com>", &["INBOX"]);
            first["threadId"] = json!(id);
            let mut reply = message(
                &format!("{id}b"),
                base + 1_000,
                "Me <me@example.com>",
                &["SENT"],
            );
            reply["threadId"] = json!(id);
            threads.insert(id.clone(), json!({"id":id,"messages":[first, reply]}));
        }
        (
            json!({"messages":listed,"nextPageToken":"page-2","resultSizeEstimate":42}),
            threads,
        )
    }

    fn transport() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[tokio::test]
    async fn a_page_lists_then_reads_metadata_four_at_a_time_and_charges_documented_costs() {
        if crate::mail::tests::isolated() {
            return;
        }
        let _fixture = fixture();
        let (list, threads) = listing(6);
        let peer = peer(list, threads, Duration::from_millis(60)).await;
        let session = Session::default();
        let page = gmail_http::with_test_transport(transport(), peer.origin.clone(), async {
            session
                .call(
                    "gmail.threads",
                    &json!({"accountId":ACCOUNT,"query":"in:inbox","pageSize":6,"pageToken":"page-1"}),
                )
                .await
        })
        .await
        .unwrap();
        assert_eq!(page["nextPageToken"], "page-2");
        assert_eq!(page["resultSizeEstimate"], 42);
        let rows = page["threads"].as_array().unwrap();
        // Listing order is kept although the reads ran concurrently.
        let ids: Vec<_> = rows
            .iter()
            .map(|r| r["threadId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["t0", "t1", "t2", "t3", "t4", "t5"]);
        assert_eq!(rows[0]["id"], "t0b");
        assert_eq!(rows[0]["thread"]["count"], 2);
        assert_eq!(rows[0]["thread"]["memberIds"], json!(["t0a", "t0b"]));

        let targets = peer.targets();
        assert_eq!(
            targets.iter().filter(|t| t.starts_with("/token")).count(),
            1
        );
        let lists: Vec<_> = targets
            .iter()
            .filter(|t| t.starts_with("/gmail/v1/users/me/messages?"))
            .collect();
        assert_eq!(lists.len(), 1);
        assert!(lists[0].contains("q=in%3Ainbox"));
        assert!(lists[0].contains("maxResults=6"));
        assert!(lists[0].contains("pageToken=page-1"));
        assert_eq!(peer.thread_gets(), 6);
        for get in targets
            .iter()
            .filter(|t| t.starts_with("/gmail/v1/users/me/threads/"))
        {
            assert!(get.contains("format=metadata"), "{get}");
            assert!(!get.contains("format=full"));
            for header in METADATA_HEADERS {
                assert!(
                    get.contains(&format!("metadataHeaders={header}")),
                    "{get} {header}"
                );
            }
        }
        let most = peer.most_in_flight.load(Ordering::SeqCst);
        assert!(
            (2..=CONCURRENCY).contains(&most),
            "{most} reads in flight at once"
        );
        // messages.list (5) and six threads.get in metadata format (40 each):
        // a conversation listed twice is read once.
        let account = session.account(ACCOUNT).unwrap();
        assert_eq!(account.charged.load(Ordering::SeqCst), 5 + 6 * 40);
        assert_eq!(peer.in_flight.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn dropping_the_call_stops_the_page_without_further_reads() {
        if crate::mail::tests::isolated() {
            return;
        }
        let _fixture = fixture();
        let (list, threads) = listing(12);
        let peer = peer(list, threads, Duration::from_secs(2)).await;
        let session = Session::default();
        let params = json!({"accountId":ACCOUNT,"query":"in:inbox","pageSize":12});
        gmail_http::with_test_transport(transport(), peer.origin.clone(), async {
            // Drop the call while its first reads are on the wire.
            tokio::select! {
                answer = session.call("gmail.threads", &params) => {
                    panic!("the page must still be reading when dropped: {answer:?}")
                }
                _ = async {
                    while peer.thread_gets() < CONCURRENCY {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                } => {}
            }
        })
        .await;
        let started = peer.thread_gets();
        assert_eq!(started, CONCURRENCY);
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(peer.thread_gets(), started, "no read starts after the drop");
    }

    #[tokio::test]
    async fn requests_are_validated_before_credentials_or_network() {
        let session = Session::default();
        for params in [
            json!({"accountId":ACCOUNT,"pageSize":0}),
            json!({"accountId":ACCOUNT,"pageSize":101}),
            json!({"accountId":ACCOUNT,"pageSize":"25"}),
            json!({"accountId":ACCOUNT,"query":"in:inbox\n"}),
            json!({"accountId":ACCOUNT,"full":true}),
            json!({"query":"in:inbox"}),
        ] {
            assert_eq!(
                session.call("gmail.threads", &params).await,
                Err("invalid_params"),
                "{params}"
            );
        }
    }
}

#[test]
fn a_mixed_member_is_the_conversations_attachment_probe() {
    use super::{conversation, mixed};
    let plain = serde_json::json!({"payload": {"mimeType": "multipart/alternative"}});
    let by_type = serde_json::json!({"payload": {"mimeType": "multipart/mixed"}});
    let by_header = serde_json::json!({"payload": {"headers": [
        {"name": "Content-Type", "value": "Multipart/Mixed; boundary=x"}]}});
    assert!(!mixed(&plain));
    assert!(mixed(&by_type));
    assert!(mixed(&by_header));
    let member = |id: &str, date: &str, mime: &str| serde_json::json!({
        "id": id, "threadId": "t", "internalDate": date, "labelIds": ["INBOX"],
        "payload": {"mimeType": mime, "headers": [
            {"name": "From", "value": "Ada <ada@example.com>"},
            {"name": "Subject", "value": "Notes"}]}});
    let thread = serde_json::json!({"id": "t", "messages": [
        member("m1", "1000", "multipart/mixed"),
        member("m2", "2000", "multipart/alternative")]});
    let row = conversation(&thread, (false, false), 3000).unwrap().unwrap();
    assert_eq!(row["attachmentProbe"], "m1");
    let none = serde_json::json!({"id": "t", "messages": [member("m2", "2000", "text/plain")]});
    let row = conversation(&none, (false, false), 3000).unwrap().unwrap();
    assert!(row.get("attachmentProbe").is_none());
}
