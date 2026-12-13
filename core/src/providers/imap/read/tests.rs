use super::*;
#[test]
fn octet_literals_do_not_create_responses_or_fetch_fields() {
    let raw = b"Subject: test\r\n\r\n* 8 FETCH (UID 999)\r\n\xc3\xa9";
    let data=[format!("* 1 FETCH (UID 42 FLAGS (\\Seen) INTERNALDATE \"11-Sep-2026 12:00:00 +0000\" RFC822.SIZE 100 BODY[] {{{}}}\r\n",raw.len()).as_bytes(),raw,b")\r\nO1 OK done\r\n"].concat();
    let boxes = parse_folders(b"* LIST (\\Inbox) \"/\" INBOX\r\n").unwrap();
    let parsed = parse_messages(&data, "INBOX", 1, true, &boxes).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0]["id"], "1.42:INBOX");
    assert_eq!(parsed[0]["labelIds"], json!(["INBOX"]));
    assert_eq!(parsed[0]["payload"]["headers"][0]["value"], "test");
    assert_eq!(
        fetched_dates(&data)
            .unwrap()
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [42]
    );
}
#[test]
fn list_handles_literals_noselect_special_use_and_modified_utf7() {
    let boxes=parse_folders(b"* CAPABILITY IMAP4rev1 ID MOVE\r\n* LIST (\\Noselect) \"/\" Root\r\n* LIST (\\Sent) \"/\" {10}\r\nSent Items\r\n* LIST () NIL &ZeVnLIqe-\r\n").unwrap();
    assert_eq!(resolve(&boxes, "\\Sent").unwrap(), "Sent Items");
    assert_eq!(resolve(&boxes, "\\Trash"), Err("imap_folder_unavailable"));
    let value = folders_value(&boxes);
    assert_eq!(value["labels"].as_array().unwrap().len(), 2);
    assert_eq!(value["labels"][1]["name"], "日本語");
    assert_eq!(value["labels"][1]["id"], "&ZeVnLIqe-");
    assert_eq!(value["labels"][1]["rawName"], "&ZeVnLIqe-");
}
#[test]
fn date_pages_are_descending_unique_with_uid_tiebreaker() {
    let dates = BTreeMap::from([(4, 100), (7, 200), (99, 300)]);
    let result = page(&[7, 4, 7, 99], &dates, "INBOX", 1, 1, 2, true);
    assert_eq!(result["ids"], json!(["1.7:INBOX", "1.4:INBOX"]));
    assert_eq!(result["nextPageToken"], "1.3");
    assert_eq!(result["estimate"], 4);
    let dates = fetched_dates(b"* 1 FETCH (UID 1 INTERNALDATE \" 1-Sep-2026 12:00:00 +0200\")\r\n* 2 FETCH (INTERNALDATE \"01-Sep-2026 10:00:00 +0000\" UID 2)\r\n* 3 FETCH (UID 3 INTERNALDATE \"invalid\")\r\n").unwrap();
    assert_eq!(
        page(&[1, 2, 3, 4], &dates, "INBOX", 1, 0, 10, false)["ids"],
        json!(["1.2:INBOX", "1.1:INBOX", "1.4:INBOX", "1.3:INBOX"])
    );
    assert_eq!(
        query("folder:\"Sent Items\" UNSEEN").unwrap(),
        ("Sent Items".into(), "UNSEEN".into())
    );
    assert!(query("folder:INBOX ALL\r\nEXPUNGE").is_err());
    assert_eq!(
        search_uids(b"* SEARCH 10 7 10\r\nO1 OK done\r\n").unwrap(),
        [7, 10]
    );
}
#[test]
fn parser_bounds_nesting_and_truncated_literals() {
    assert!(nodes(&[b'('; 100]).is_err());
    assert!(nodes(b"* LIST () NIL {20}\r\nshort").is_err());
}
async fn greeting(w: &mut Wire) {
    write(w, b"* OK ready\r\n").await.unwrap();
    assert!(line(w).await.unwrap().starts_with(b"O1 LOGIN"));
    write(w, b"O1 OK login\r\n").await.unwrap();
    for _ in 0..2 {
        assert_eq!(line(w).await.unwrap(), b"O1 CAPABILITY\r\n");
        write(w, b"* CAPABILITY IMAP4rev1\r\nO1 OK caps\r\n")
            .await
            .unwrap();
    }
    assert_eq!(line(w).await.unwrap(), b"O1 LIST \"\" \"*\"\r\n");
    write(w, b"* LIST () \"/\" INBOX\r\nO1 OK folders\r\n")
        .await
        .unwrap();
}
async fn select(w: &mut Wire) {
    assert_eq!(line(w).await.unwrap(), b"O1 SELECT \"INBOX\"\r\n");
    write(w, b"* OK [UIDVALIDITY 1] valid\r\nO1 OK selected\r\n")
        .await
        .unwrap();
}
fn params(port: u16) -> Value {
    json!({"settings":{"imapHost":"127.0.0.1","imapPort":port,"username":"synthetic","insecure":true,"testPlaintext":true},"credential":"synthetic:secret","oauth":false,"query":"folder:INBOX UNSEEN","limit":3,"progressive":true,"requestToken":"request-1"})
}
#[tokio::test]
async fn sparse_search_orders_by_date_before_paging_even_when_progressive() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut w: Wire = BufReader::new(Box::new(stream));
        greeting(&mut w).await;
        select(&mut w).await;
        for page_index in 0..2 {
            assert_eq!(line(&mut w).await.unwrap(), b"O1 UID FETCH 1:* (UID)\r\n");
            write(&mut w, b"* 1 FETCH (UID 7)\r\n* 2 FETCH (UID 1000)\r\n* 3 FETCH (UID 50000)\r\nO1 OK snapshot\r\n").await.unwrap();
            assert_eq!(
                line(&mut w).await.unwrap(),
                b"O1 UID FETCH 7:50000 (UID INTERNALDATE)\r\n"
            );
            write(&mut w,b"* 1 FETCH (UID 7 INTERNALDATE \"23-Sep-2026 12:00:00 +0000\")\r\n* 2 FETCH (UID 1000 INTERNALDATE \"22-Sep-2026 12:00:00 +0000\")\r\n* 3 FETCH (UID 50000 INTERNALDATE \"21-Sep-2026 12:00:00 +0000\")\r\nO1 OK snapshot\r\n").await.unwrap();
            assert_eq!(
                line(&mut w).await.unwrap(),
                b"O1 UID SEARCH UID 7:50000 UNSEEN\r\n"
            );
            write(&mut w, b"* SEARCH 7 1000 50000\r\nO1 OK found\r\n")
                .await
                .unwrap();
            if page_index == 0 {
                select(&mut w).await;
            }
        }
    });
    let mut p = params(port);
    p["limit"] = json!(2);
    let first = super::super::call("imap.list", &p).await.unwrap();
    assert_eq!(first["page"]["ids"], json!(["1.7:INBOX", "1.1000:INBOX"]));
    assert!(first["continuation"].is_null());
    p["pageToken"] = first["page"]["nextPageToken"].clone();
    let second = super::super::call("imap.list", &p).await.unwrap();
    assert_eq!(second["page"]["ids"], json!(["1.50000:INBOX"]));
    assert_eq!(second["page"]["nextPageToken"], "");
    peer.await.unwrap();
}
#[test]
fn unsolicited_flags_preserve_snapshot_dates() {
    let dates = fetched_dates(b"* 1 FETCH (UID 7 INTERNALDATE \"23-Sep-2026 12:00:00 +0000\")\r\n* 2 FETCH (UID 8 FLAGS ())\r\n* 2 FETCH (UID 8 INTERNALDATE \"22-Sep-2026 12:00:00 +0000\")\r\n* 1 FETCH (UID 7 FLAGS (\\Seen))\r\n").unwrap();
    assert_eq!(
        page(&[7, 8], &dates, "INBOX", 1, 0, 1, false)["ids"],
        json!(["1.7:INBOX"])
    );
}

#[tokio::test]
async fn date_scan_fits_a_server_capping_each_argument_at_4096_bytes() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut w: Wire = BufReader::new(Box::new(stream));
        greeting(&mut w).await;
        // A sparse four-digit inbox: as a comma list its UIDs need ~9 KB.
        let inbox: Vec<u32> = (4..=2300).filter(|uid| uid % 7 != 0).collect();
        while let Ok(raw) = line(&mut w).await {
            let request = String::from_utf8(raw).unwrap();
            let request = request.trim_end();
            // Stalwart refuses any single argument longer than 4096 bytes.
            if request.split(' ').any(|arg| arg.len() > 4096) {
                write(
                    &mut w,
                    b"O1 BAD [PARSE] Argument exceeds maximum length of 4096 bytes.\r\n",
                )
                .await
                .unwrap();
                continue;
            }
            let mut response = String::new();
            if request == "O1 SELECT \"INBOX\"" {
                response.push_str("* OK [UIDVALIDITY 1] valid\r\nO1 OK selected\r\n");
            } else if let Some(fetch) = request.strip_prefix("O1 UID FETCH ") {
                let (set, fields) = fetch.split_once(' ').unwrap();
                let wanted = |uid: u32| {
                    set.split(',').any(|part| match part.split_once(':') {
                        Some((first, "*")) => uid >= first.parse().unwrap(),
                        Some((first, last)) => {
                            (first.parse().unwrap()..=last.parse().unwrap()).contains(&uid)
                        }
                        None => uid == part.parse::<u32>().unwrap(),
                    })
                };
                let dated = fields.contains("INTERNALDATE");
                for uid in inbox.iter().copied().filter(|uid| wanted(*uid)) {
                    response.push_str(&if dated {
                        format!("* {uid} FETCH (UID {uid} INTERNALDATE \"21-Sep-2026 12:00:00 +0000\")\r\n")
                    } else {
                        format!("* {uid} FETCH (UID {uid})\r\n")
                    });
                }
                response.push_str("O1 OK fetched\r\n");
            } else {
                panic!("unexpected command: {request}");
            }
            write(&mut w, response.as_bytes()).await.unwrap();
        }
    });
    let mut p = params(port);
    p["query"] = json!("folder:INBOX");
    let page = super::super::call("imap.list", &p).await.unwrap();
    assert_eq!(
        page["page"]["ids"],
        json!(["1.2300:INBOX", "1.2299:INBOX", "1.2298:INBOX"])
    );
    peer.abort();
}

#[tokio::test]
async fn multi_window_dates_settle_before_paging_and_ignore_unsolicited_flags() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut w: Wire = BufReader::new(Box::new(stream));
        greeting(&mut w).await;
        let mut searches = 0;
        let mut batches = Vec::new();
        loop {
            let request = String::from_utf8(line(&mut w).await.unwrap()).unwrap();
            let mut response = String::new();
            if request == "O1 SELECT \"INBOX\"\r\n" {
                response.push_str("* OK [UIDVALIDITY 1] valid\r\nO1 OK selected\r\n");
            } else if let Some(fetch) = request.strip_prefix("O1 UID FETCH ") {
                let (set, fields) = fetch.split_once(' ').unwrap();
                let ids: Vec<u32> = if set == "1:*" {
                    (1..=4100).collect()
                } else {
                    let (first, last) = set.split_once(':').unwrap_or((set, set));
                    (first.parse().unwrap()..=last.parse().unwrap()).collect()
                };
                let dated = fields.contains("INTERNALDATE");
                if dated {
                    assert!(ids.len() <= 4096, "date response must be bounded");
                    batches.push(ids.len());
                }
                for uid in ids {
                    // Date order deliberately crosses the 4096-message boundary.
                    let day = match uid {
                        1 => 24,
                        4097 => 23,
                        2 => 22,
                        _ => 21,
                    };
                    response.push_str(&if dated {
                        format!("* {uid} FETCH (UID {uid} INTERNALDATE \"{day}-Sep-2026 12:00:00 +0000\")\r\n")
                    } else {
                        format!("* {uid} FETCH (UID {uid})\r\n")
                    });
                }
                // Both within and outside the current batch: neither may erase
                // UID 1's date or add a post-snapshot arrival to the page.
                if dated {
                    response.push_str(
                        "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n* 4101 FETCH (UID 4101 FLAGS ())\r\n",
                    );
                }
                response.push_str("O1 OK fetched\r\n");
            } else if let Some(search) = request.strip_prefix("O1 UID SEARCH UID ") {
                let (range, _) = search.split_once(' ').unwrap();
                let (first, last) = range.split_once(':').unwrap();
                let first: u32 = first.parse().unwrap();
                let last: u32 = last.parse().unwrap();
                response.push_str("* SEARCH");
                for uid in first..=last.min(4100) {
                    response.push_str(&format!(" {uid}"));
                }
                response.push_str("\r\nO1 OK searched\r\n");
                searches += 1;
            } else {
                panic!("unexpected command: {request}");
            }
            write(&mut w, response.as_bytes()).await.unwrap();
            if searches == 4 {
                break;
            }
        }
        assert_eq!(batches, [4096, 4, 4096, 4]);
    });
    let mut p = params(port);
    p["limit"] = json!(2);
    // Also usable as a runtime regression on the old UID-only implementation:
    // it understands the same snapshot/search commands but chooses the wrong page.
    p["progressive"] = json!(false);
    let first = super::super::call("imap.list", &p).await.unwrap();
    assert_eq!(first["page"]["ids"], json!(["1.1:INBOX", "1.4097:INBOX"]));
    assert!(first["continuation"].is_null());
    p["pageToken"] = first["page"]["nextPageToken"].clone();
    let second = super::super::call("imap.list", &p).await.unwrap();
    assert_eq!(second["page"]["ids"], json!(["1.2:INBOX", "1.4100:INBOX"]));
    peer.await.unwrap();
}

#[tokio::test]
async fn native_metadata_fetch_and_mime_parse_stay_in_backend() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut w: Wire = BufReader::new(Box::new(stream));
        greeting(&mut w).await;
        select(&mut w).await;
        assert_eq!(line(&mut w).await.unwrap(),b"O1 UID FETCH 7,8 (UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE MESSAGE-ID REPLY-TO LIST-UNSUBSCRIBE)] BODY.PEEK[HEADER.FIELDS (CONTENT-TYPE CONTENT-TRANSFER-ENCODING)] BODY.PEEK[TEXT]<0.4096>)\r\n");
        for uid in [8, 7] {
            let raw = format!("From: Test <test@example.org>\r\nSubject: Message {uid}\r\n\r\n");
            write(&mut w,format!("* {uid} FETCH (UID {uid} FLAGS (\\Flagged) RFC822.SIZE 88 BODY[HEADER.FIELDS (FROM SUBJECT)] {{{}}}\r\n{raw})\r\n",raw.len()).as_bytes()).await.unwrap();
        }
        write(&mut w, b"O1 OK fetched\r\n").await.unwrap();
    });
    let mut p = params(port);
    p["ids"] = json!(["1.7:INBOX", "1.8:INBOX"]);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    assert_eq!(result["messages"][0]["id"], "1.7:INBOX");
    assert_eq!(result["messages"][1]["id"], "1.8:INBOX");
    assert_eq!(
        result["messages"][0]["labelIds"],
        json!(["UNREAD", "STARRED", "INBOX"])
    );
    assert_eq!(
        result["messages"][0]["payload"]["headers"][1]["value"],
        "Message 7"
    );
    peer.await.unwrap();
}
#[tokio::test]
async fn original_query_controls_are_rejected_before_connecting() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    for suffix in ["\r", "\n", "\r\n", "\0", "\t", "\x7f"] {
        for query in ["folder:INBOX UNSEEN", "search:TEXT \"1Password\""] {
            let mut p = params(port);
            p["query"] = json!(format!("{query}{suffix}"));
            assert_eq!(
                super::super::call("imap.list", &p).await,
                Err("invalid_params")
            );
        }
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(20), listener.accept())
            .await
            .is_err()
    );
}
/// A 10 000-message INBOX on a server that answers every command in three
/// seconds: nine replies, twenty-seven seconds, and nothing wrong with either
/// side. The call budget has to clear that, because what it exists to stop is a
/// call that never ends rather than one that is merely slow. Real seconds, on
/// purpose: the budget this replaces is a wall-clock 22 s, and there is no way
/// to spend more than that without spending it.
#[tokio::test]
async fn a_slow_server_that_answers_every_command_still_pages() {
    const SLOW: Duration = Duration::from_secs(3);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut w: Wire = BufReader::new(Box::new(stream));
        write(&mut w, b"* OK ready\r\n").await.unwrap();
        let mut replies = 0u32;
        loop {
            let request = String::from_utf8(line(&mut w).await.unwrap()).unwrap();
            replies += 1;
            // Well inside one command's budget, and well outside the call's
            // old one once the conversation has run its length.
            tokio::time::sleep(SLOW).await;
            let mut response = String::new();
            let last = if request.starts_with("O1 LOGIN") {
                response.push_str("O1 OK login\r\n");
                false
            } else if request.starts_with("O1 CAPABILITY") {
                response.push_str("* CAPABILITY IMAP4rev1\r\nO1 OK caps\r\n");
                false
            } else if request.starts_with("O1 LIST") {
                response.push_str("* LIST () \"/\" INBOX\r\nO1 OK folders\r\n");
                false
            } else if request == "O1 SELECT \"INBOX\"\r\n" {
                response.push_str("* OK [UIDVALIDITY 1] valid\r\nO1 OK selected\r\n");
                false
            } else if let Some(fetch) = request.strip_prefix("O1 UID FETCH ") {
                let (set, fields) = fetch.trim_end().split_once(' ').unwrap();
                let dated = fields.contains("INTERNALDATE");
                let ids: Vec<u32> = if set == "1:*" {
                    (1..=9000).collect()
                } else {
                    let (first, last) = set.split_once(':').unwrap_or((set, set));
                    (first.parse().unwrap()..=last.parse().unwrap()).collect()
                };
                for uid in &ids {
                    response.push_str(&if dated {
                        format!("* {uid} FETCH (UID {uid} INTERNALDATE \"21-Sep-2026 12:00:00 +0000\")\r\n")
                    } else {
                        format!("* {uid} FETCH (UID {uid})\r\n")
                    });
                }
                response.push_str("O1 OK fetched\r\n");
                // The snapshot, then one date window per 4 096 UIDs.
                dated && ids.last() == Some(&9000)
            } else {
                panic!("unexpected command: {request}");
            };
            write(&mut w, response.as_bytes()).await.unwrap();
            if last {
                break;
            }
        }
        replies
    });
    let mut p = params(port);
    p["query"] = json!("folder:INBOX");
    p["limit"] = json!(3);
    let listed = super::super::call("imap.list", &p).await.unwrap();
    assert_eq!(
        listed["page"]["ids"],
        json!(["1.9000:INBOX", "1.8999:INBOX", "1.8998:INBOX"])
    );
    let replies = peer.await.unwrap();
    assert!(replies >= 9, "the conversation has to be the long one");
    assert!(
        SLOW * replies > Duration::from_secs(22),
        "the test only means something while the conversation outlasts the budget it replaced"
    );
}
/// The other half of the same budget: a server that takes a command and then
/// says nothing is a hang, and it has to end the call long before the whole
/// conversation's allowance would. Thirty real seconds, for the reason above.
#[tokio::test]
async fn a_command_that_is_never_answered_ends_the_call() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut w: Wire = BufReader::new(Box::new(stream));
        write(&mut w, b"* OK ready\r\n").await.unwrap();
        assert!(line(&mut w).await.unwrap().starts_with(b"O1 LOGIN"));
        tokio::time::sleep(Duration::from_secs(3600)).await;
    });
    assert_eq!(
        super::super::call("imap.list", &params(port)).await,
        Err("request_timed_out")
    );
    peer.abort();
}
#[test]
fn non_ascii_search_declares_utf8_charset() {
    assert_eq!(
        uid_search("UID 1:9 TEXT \"invoice\""),
        "UID SEARCH UID 1:9 TEXT \"invoice\""
    );
    assert_eq!(
        uid_search("UID 1:9 TEXT \"ατομικής\""),
        "UID SEARCH CHARSET UTF-8 UID 1:9 TEXT \"ατομικής\""
    );
}

#[test]
fn a_full_read_carries_a_message_larger_than_the_generic_parse_limit() {
    // ~17 MiB of attachment, base64-encoded to ~23 MiB: over MAX_MESSAGE, under LIMIT.
    let attachment = "QUFB".repeat(17 * 1024 * 1024 / 3);
    let raw = format!(
        "Subject: big\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhello\r\n--b\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=big.bin\r\nContent-Transfer-Encoding: base64\r\n\r\n{attachment}\r\n--b--\r\n"
    );
    assert!(raw.len() > crate::message::MAX_MESSAGE && raw.len() < LIMIT);
    let data = [
        format!(
            "* 1 FETCH (UID 7 RFC822.SIZE {} BODY[] {{{}}}\r\n",
            raw.len(),
            raw.len()
        )
        .as_bytes(),
        raw.as_bytes(),
        b")\r\nO1 OK done\r\n",
    ]
    .concat();
    let boxes = parse_folders(b"* LIST (\\Inbox) \"/\" INBOX\r\n").unwrap();
    let parsed = parse_messages(&data, "INBOX", 1, true, &boxes).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0]["id"], "1.7:INBOX");
}
#[test]
fn list_decodes_modified_utf7_surrogate_pairs() {
    let boxes = parse_folders(b"* LIST () \"/\" \"&XeVPXA-/&W6JiNw- &2D3eAA-\"\r\n").unwrap();
    let value = folders_value(&boxes);
    let label = value["labels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == "&XeVPXA-/&W6JiNw- &2D3eAA-")
        .expect("the folder is listed");
    assert_eq!(label["name"], "工作/客户 😀");
}
#[test]
fn a_page_where_every_fetch_failed_reports_the_failure() {
    assert_eq!(
        complete_or_failed(&[], Some("mail_auth_failed")),
        Err("mail_auth_failed")
    );
    assert!(complete_or_failed(&[json!({"id":"1"})], Some("mail_network_failed")).is_ok());
    assert!(complete_or_failed(&[], None).is_ok());
}

#[test]
fn status_text_is_free_text_not_structure() {
    let data = b"* OK [UIDVALIDITY 7] Hi :) don't \"quote ( {5}\r\n\
* NO Quota ) exceeded \"\r\n\
* BAD bad { token\r\n\
* PREAUTH ready (( here\r\n\
* BYE logging out )\r\n\
+ go ahead (\r\n\
* SEARCH 4 9\r\n\
* 1 FETCH (UID 9 BODY[] {3}\r\nab))\r\n\
A1 OK [READ-WRITE] done ) \"{\r\n";
    let rows = nodes(data).unwrap();
    assert_eq!(rows.len(), 9);
    assert_eq!(rows[0][2].text(), b"[UIDVALIDITY 7]");
    assert_eq!(rows[0][3].text(), b"Hi :) don't \"quote ( {5}");
    assert_eq!(rows[1][2].text(), b"Quota ) exceeded \"");
    assert_eq!(rows[8][1].text(), b"OK");
    assert_eq!(rows[8][3].text(), b"done ) \"{");
    assert_eq!(search_uids(data).unwrap(), vec![4, 9]);
    assert_eq!(rows[7][3].list()[3].text(), b"ab)");
    assert_eq!(nodes(b"A1 OK done (").unwrap()[0][2].text(), b"done (");
    let code = nodes(b"* OK [X [a]] t\r\n* NO [oops ( text\r\n* OK\r\n").unwrap();
    assert_eq!(code[0][2].text(), b"[X [a]]");
    assert_eq!(code[0][3].text(), b"t");
    assert_eq!(code[1][2].text(), b"[oops ( text");
    assert_eq!(code[2].len(), 2);
    // Structure outside status text is still validated.
    assert!(nodes(b"* LIST (\\HasNoChildren \"/\" INBOX\r\n").is_err());
    assert!(nodes(b"* SEARCH 1 )\r\n").is_err());
}
#[test]
fn archive_fallback_matches_namespaced_folders() {
    // #625: Dovecot-style namespace with no \Archive attribute.
    let boxes = parse_folders(
        b"* LIST () \".\" INBOX\r\n* LIST () \".\" INBOX.Archive\r\n* LIST () \".\" INBOX.Sent\r\n",
    )
    .unwrap();
    assert_eq!(resolve(&boxes, "\\Archive").unwrap(), "INBOX.Archive");
    assert_eq!(resolve(&boxes, "\\Sent").unwrap(), "INBOX.Sent");
    let boxes =
        parse_folders(b"* LIST () \"/\" INBOX\r\n* LIST () \"/\" INBOX/Archives\r\n").unwrap();
    assert_eq!(resolve(&boxes, "\\Archive").unwrap(), "INBOX/Archives");
    // A segment that merely ends in the name does not match without a delimiter.
    let boxes = parse_folders(b"* LIST () \".\" INBOX\r\n* LIST () \".\" OldArchive\r\n").unwrap();
    assert!(resolve(&boxes, "\\Archive").is_err());
}
#[test]
fn archive_attribute_wins_over_name_fallback() {
    let boxes =
        parse_folders(b"* LIST () \".\" INBOX\r\n* LIST (\\Archive) \".\" Stored\r\n").unwrap();
    assert_eq!(resolve(&boxes, "\\Archive").unwrap(), "Stored");
    let boxes = parse_folders(b"* LIST () \".\" INBOX.Archive\r\n* LIST (\\Archive) \".\" Stored\r\n* LIST () \".\" Archive\r\n").unwrap();
    assert_eq!(resolve(&boxes, "\\Archive").unwrap(), "Stored");
    // Without an attribute a top-level name beats a namespaced one.
    let boxes =
        parse_folders(b"* LIST () \".\" INBOX.Archive\r\n* LIST () \".\" Archive\r\n").unwrap();
    assert_eq!(resolve(&boxes, "\\Archive").unwrap(), "Archive");
}

#[tokio::test]
async fn folder_page_and_continuation_expire_before_reusing_an_old_snapshot() {
    for (page, continuation) in [("17.1", false), ("1", false), ("", true)] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut p = params(listener.local_addr().unwrap().port());
        let peer = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut w: Wire = BufReader::new(Box::new(socket));
            greeting(&mut w).await;
            assert_eq!(line(&mut w).await.unwrap(), b"O1 SELECT \"INBOX\"\r\n");
            write(
                &mut w,
                b"* OK [UIDVALIDITY 29] current\r\nO1 OK selected\r\n",
            )
            .await
            .unwrap();
            assert_eq!(w.read(&mut [0]).await.unwrap(), 0);
        });
        p["pageToken"] = json!(page);
        if continuation {
            let state = json!({"folder":"INBOX","criteria":"UNSEEN","requestToken":p["requestToken"],"found":[42],"ceiling":42});
            p["continuation"] = json!(URL_SAFE_NO_PAD.encode(state.to_string()));
        }
        assert_eq!(
            super::super::call("imap.listContinue", &p).await,
            Err("imap_search_expired")
        );
        peer.await.unwrap();
    }
}
/// One header-only FETCH row as a server answers `row_items()`.
fn header_row(uid: u32, structure: &str, mime: &str, text: &[u8]) -> Vec<u8> {
    let head = format!("From: Ada <ada@example.org>\r\nSubject: Row {uid}\r\n\r\n");
    let mime = format!("{mime}\r\n\r\n");
    [
        format!("* {uid} FETCH (UID {uid} FLAGS (\\Seen) RFC822.SIZE 9000 BODYSTRUCTURE {structure} BODY[HEADER.FIELDS (FROM TO CC SUBJECT DATE MESSAGE-ID REPLY-TO LIST-UNSUBSCRIBE)] {{{}}}\r\n{head} BODY[HEADER.FIELDS (CONTENT-TYPE CONTENT-TRANSFER-ENCODING)] {{{}}}\r\n{mime} BODY[TEXT]<0> {{{}}}\r\n", head.len(), mime.len(), text.len()).as_bytes(),
        text,
        b")\r\n",
    ]
    .concat()
}
const PLAIN: &str =
    "(\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" 12 1 NIL NIL NIL NIL)";
fn header_rows(data: &[u8]) -> Vec<Value> {
    let boxes = parse_folders(b"* LIST (\\Inbox) \"/\" INBOX\r\n").unwrap();
    parse_messages(data, "INBOX", 1, false, &boxes).unwrap()
}
fn summary_of(message: &Value) -> Value {
    crate::message::content::summarize(message, 0).unwrap()
}
#[test]
fn a_header_only_row_previews_its_plain_text() {
    let rows = header_rows(&header_row(
        1,
        PLAIN,
        "Content-Type: text/plain; charset=utf-8",
        "Hello  there,\r\nsee you <soon> & bring 3 < 4.\r\n".as_bytes(),
    ));
    assert_eq!(rows.len(), 1);
    // The payload is the row's headers only, exactly as before.
    let payload = &rows[0]["payload"];
    assert_eq!(payload["headers"].as_array().unwrap().len(), 2);
    assert_eq!(payload["parts"], json!([]));
    assert_eq!(payload["body"]["size"], 0);
    let summary = summary_of(&rows[0]);
    assert_eq!(
        summary["snippet"],
        "Hello there, see you <soon> & bring 3 < 4."
    );
    assert_eq!(summary["subject"], "Row 1");
    assert_eq!(summary["attachmentCount"], 0);
    assert_eq!(summary["attachments"], json!([]));
}
#[test]
fn a_header_only_row_previews_html_when_there_is_no_plain_part() {
    let html = "<!DOCTYPE html><html><head><title>Newsletter</title><style>p{color:red}</style></head><body><img src=\"cid:logo\" alt=\"Logo\"><p>Hi&nbsp;<b>Ada</b>,</p><div>Your order shipped.</div><!-- tracking --></body></html>";
    let rows = header_rows(&header_row(
        2,
        "(\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" 200 4 NIL NIL NIL NIL)",
        "Content-Type: text/html; charset=utf-8",
        html.as_bytes(),
    ));
    assert_eq!(
        summary_of(&rows[0])["snippet"],
        "Hi Ada, Your order shipped."
    );
    // A cut inside the head's style block leaves nothing of the CSS.
    let cut = "<html><head><style>body{margin:0} .x{color:blue}";
    let rows = header_rows(&header_row(
        3,
        PLAIN,
        "Content-Type: text/html",
        cut.as_bytes(),
    ));
    assert_eq!(summary_of(&rows[0])["snippet"], "");
}
#[test]
fn a_header_only_row_previews_the_plain_alternative() {
    let text = "This is a multi-part message in MIME format.\r\n--alt\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>HTML version</p>\r\n--alt\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nCaf=E9 version\r\n--alt--\r\n";
    let rows = header_rows(&header_row(
        4,
        "((\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" 20 1 NIL NIL NIL NIL)(\"TEXT\" \"PLAIN\" (\"CHARSET\" \"iso-8859-1\") NIL NIL \"QUOTED-PRINTABLE\" 15 1 NIL NIL NIL NIL) \"ALTERNATIVE\" (\"BOUNDARY\" \"alt\") NIL NIL NIL)",
        "Content-Type: multipart/alternative;\r\n boundary=\"alt\"",
        text.as_bytes(),
    ));
    assert_eq!(summary_of(&rows[0])["snippet"], "Café version");
}
#[test]
fn a_header_only_row_previews_quoted_printable() {
    let rows = header_rows(&header_row(
        5,
        PLAIN,
        "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable",
        b"Caf=C3=A9 au lait, a very long line that is soft=\r\n broken here.\r\n",
    ));
    assert_eq!(
        summary_of(&rows[0])["snippet"],
        "Café au lait, a very long line that is soft broken here."
    );
}
#[test]
fn a_base64_part_cut_mid_line_still_previews_and_a_broken_one_previews_nothing() {
    use base64::engine::general_purpose::STANDARD;
    let words = "Quarterly figures are attached. ".repeat(200);
    let encoded = STANDARD.encode(words.as_bytes());
    let lines: Vec<&str> = encoded
        .as_bytes()
        .chunks(76)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    let body = format!(
        "--mix\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--mix\r\nContent-Type: application/pdf; name=a.pdf\r\n\r\nJVBER\r\n--mix--\r\n",
        lines.join("\r\n")
    );
    // The server's partial: the first PREVIEW_BYTES, cut inside a base64 line
    // and before the part's closing boundary.
    let partial = &body.as_bytes()[..PREVIEW_BYTES];
    assert_ne!(partial.last(), Some(&b'\n'));
    let rows = header_rows(&header_row(
        6,
        PLAIN,
        "Content-Type: multipart/mixed; boundary=mix",
        partial,
    ));
    let snippet = summary_of(&rows[0])["snippet"].as_str().unwrap().to_owned();
    assert!(
        snippet.starts_with("Quarterly figures are attached. Quarterly"),
        "{snippet}"
    );
    assert!(snippet.chars().count() <= 200);
    // A part whose base64 cannot be decoded (a length no quantum fits) loses
    // its preview, never the row.
    let broken = "QUJD".repeat(100) + "QUJ";
    let data = [
        header_row(
            7,
            PLAIN,
            "Content-Type: text/plain\r\nContent-Transfer-Encoding: base64",
            broken.as_bytes(),
        ),
        header_row(8, PLAIN, "Content-Type: text/plain", b"still here"),
    ]
    .concat();
    let rows = header_rows(&data);
    assert_eq!(rows.len(), 2);
    assert_eq!(summary_of(&rows[0])["snippet"], "");
    assert_eq!(summary_of(&rows[0])["subject"], "Row 7");
    assert_eq!(summary_of(&rows[1])["snippet"], "still here");
    // NIL text and a missing MIME header section are no preview, not an error.
    let nil = b"* 9 FETCH (UID 9 BODY[HEADER.FIELDS (FROM SUBJECT)] {14}\r\nSubject: x\r\n\r\n BODY[TEXT]<0> NIL)\r\n";
    assert_eq!(header_rows(nil)[0]["snippet"], "");
}
#[test]
fn a_full_read_previews_html_when_there_is_no_plain_part() {
    let raw = "Subject: html\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><head><style>x{}</style></head><body><p>Only &lt;HTML&gt; here</p></body></html>";
    let data = [
        format!("* 1 FETCH (UID 3 BODY[] {{{}}}\r\n", raw.len()).as_bytes(),
        raw.as_bytes(),
        b")\r\n",
    ]
    .concat();
    let boxes = parse_folders(b"* LIST (\\Inbox) \"/\" INBOX\r\n").unwrap();
    let parsed = parse_messages(&data, "INBOX", 1, true, &boxes).unwrap();
    assert_eq!(summary_of(&parsed[0])["snippet"], "Only <HTML> here");
}
fn structure(text: &str) -> (u64, Vec<Value>) {
    let rows = nodes(format!("* 1 FETCH (UID 1 BODYSTRUCTURE {text})\r\n").as_bytes()).unwrap();
    structure_attachments(&rows[0][3].list()[3])
}
#[test]
fn bodystructure_without_attachments_counts_none() {
    assert_eq!(structure(PLAIN), (0, vec![]));
    let alternative = "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" 12 1 NIL NIL NIL NIL)(\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" 12 1 NIL NIL NIL NIL) \"ALTERNATIVE\" (\"BOUNDARY\" \"b\") NIL NIL NIL)";
    assert_eq!(structure(alternative), (0, vec![]));
    // A text part with a name but no attachment disposition is body, not a file.
    let named_text = "(\"TEXT\" \"CALENDAR\" (\"METHOD\" \"REQUEST\" \"NAME\" \"invite.ics\") NIL NIL \"7BIT\" 12 1 NIL NIL NIL NIL)";
    assert_eq!(structure(named_text).0, 0);
}
#[test]
fn bodystructure_counts_one_pdf() {
    let mixed = format!(
        "({PLAIN}(\"APPLICATION\" \"PDF\" (\"NAME\" \"report.pdf\") NIL NIL \"BASE64\" 1000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"report.pdf\")) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"b\") NIL NIL NIL)"
    );
    assert_eq!(
        structure(&mixed),
        (
            1,
            vec![json!({"filename":"report.pdf","mimeType":"application/pdf"})]
        )
    );
}
#[test]
fn bodystructure_counts_every_attachment_and_names_three() {
    let parts = [
        "(\"APPLICATION\" \"PDF\" NIL NIL NIL \"BASE64\" 10 NIL (\"ATTACHMENT\" (\"FILENAME*\" \"utf-8''Caf%C3%A9.pdf\")) NIL NIL)",
        "(\"IMAGE\" \"JPEG\" (\"NAME\" \"=?utf-8?B?5Zu+54mH?=.jpg\") NIL NIL \"BASE64\" 10 NIL NIL NIL NIL)",
        "(\"TEXT\" \"CSV\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" 10 1 NIL (\"attachment\" (\"filename\" \"data.csv\")) NIL NIL)",
        "(\"APPLICATION\" \"ZIP\" (\"NAME\" \"all.zip\") NIL NIL \"BASE64\" 10 NIL NIL NIL NIL)",
        "(\"MESSAGE\" \"RFC822\" NIL NIL NIL \"7BIT\" 10 (NIL \"Fwd\" NIL NIL NIL NIL NIL NIL NIL NIL) (\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 2 1 NIL NIL NIL NIL) 1 NIL (\"ATTACHMENT\" NIL) NIL NIL)",
    ]
    .concat();
    let (count, names) = structure(&format!(
        "({PLAIN}{parts} \"MIXED\" (\"BOUNDARY\" \"b\") NIL NIL NIL)"
    ));
    assert_eq!(count, 5);
    assert_eq!(
        names,
        vec![
            json!({"filename":"Café.pdf","mimeType":"application/pdf"}),
            json!({"filename":"=?utf-8?B?5Zu+54mH?=.jpg","mimeType":"image/jpeg"}),
            json!({"filename":"data.csv","mimeType":"text/csv"}),
        ]
    );
    // The summary decodes the encoded word and reports the full count.
    let message = json!({"id":"x","payload":{"headers":[],"body":{"size":0},"parts":[]},"attachmentCount":count,"attachments":names});
    let summary = summary_of(&message);
    assert_eq!(summary["attachmentCount"], 5);
    assert_eq!(summary["attachments"][1]["filename"], "图片.jpg");
    assert_eq!(summary["attachments"].as_array().unwrap().len(), 3);
}
#[test]
fn bodystructure_leaves_out_inline_pictures_with_a_content_id() {
    let related = format!(
        "(({PLAIN}(\"IMAGE\" \"PNG\" (\"NAME\" \"logo.png\") \"<logo@example.org>\" NIL \"BASE64\" 100 NIL (\"INLINE\" (\"FILENAME\" \"logo.png\")) NIL NIL)(\"IMAGE\" \"GIF\" NIL \"<pixel>\" NIL \"BASE64\" 10 NIL NIL NIL NIL) \"RELATED\" (\"BOUNDARY\" \"r\") NIL NIL NIL)(\"IMAGE\" \"JPEG\" (\"NAME\" \"photo.jpg\") NIL NIL \"BASE64\" 100 NIL (\"INLINE\" (\"FILENAME\" \"photo.jpg\")) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)"
    );
    assert_eq!(
        structure(&related),
        (
            1,
            vec![json!({"filename":"photo.jpg","mimeType":"image/jpeg"})]
        )
    );
}
#[test]
fn a_header_only_row_carries_its_attachments_and_a_full_read_counts_its_parts() {
    let mixed = format!(
        "({PLAIN}(\"APPLICATION\" \"PDF\" (\"NAME\" \"report.pdf\") NIL NIL \"BASE64\" 1000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"report.pdf\")) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"b\") NIL NIL NIL)"
    );
    let rows = header_rows(&header_row(1, &mixed, "Content-Type: multipart/mixed; boundary=b", b"--b\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n--b\r\nContent-Type: application/pdf; name=report.pdf\r\nContent-Disposition: attachment; filename=report.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0x\r\n"));
    let summary = summary_of(&rows[0]);
    assert_eq!(summary["snippet"], "See attached.");
    assert_eq!(summary["attachmentCount"], 1);
    assert_eq!(
        summary["attachments"],
        json!([{"filename":"report.pdf","mimeType":"application/pdf"}])
    );
    // The partial text never becomes a part of the row's payload.
    assert_eq!(rows[0]["payload"]["parts"], json!([]));
    let raw = "Subject: full\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n--b\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=report.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0x\r\n--b\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=b.png\r\nContent-Transfer-Encoding: base64\r\n\r\niVBO\r\n--b--\r\n";
    let data = [
        format!("* 1 FETCH (UID 3 BODY[] {{{}}}\r\n", raw.len()).as_bytes(),
        raw.as_bytes(),
        b")\r\n",
    ]
    .concat();
    let boxes = parse_folders(b"* LIST (\\Inbox) \"/\" INBOX\r\n").unwrap();
    let full = parse_messages(&data, "INBOX", 1, true, &boxes).unwrap();
    assert!(full[0].get("attachmentCount").is_none());
    let summary = summary_of(&full[0]);
    assert_eq!(summary["snippet"], "See attached.");
    assert_eq!(summary["attachmentCount"], 2);
    assert_eq!(
        summary["attachments"],
        json!([{"filename":"report.pdf","mimeType":"application/pdf"},{"filename":"b.png","mimeType":"image/png"}])
    );
}
#[tokio::test]
async fn a_server_that_refuses_the_preview_fetch_still_lists_headers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut w: Wire = BufReader::new(Box::new(stream));
        greeting(&mut w).await;
        select(&mut w).await;
        assert!(
            line(&mut w)
                .await
                .unwrap()
                .starts_with(b"O1 UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE ")
        );
        write(&mut w, b"O1 BAD unsupported\r\n").await.unwrap();
        assert_eq!(line(&mut w).await.unwrap(),b"O1 UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE MESSAGE-ID REPLY-TO LIST-UNSUBSCRIBE)])\r\n");
        let raw = "Subject: Plain\r\n\r\n";
        write(&mut w, format!("* 7 FETCH (UID 7 FLAGS () BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{raw})\r\nO1 OK fetched\r\n", raw.len()).as_bytes()).await.unwrap();
    });
    let mut p = params(port);
    p["ids"] = json!(["1.7:INBOX"]);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    assert_eq!(
        result["messages"][0]["payload"]["headers"][0]["value"],
        "Plain"
    );
    assert_eq!(result["messages"][0]["snippet"], "");
    peer.await.unwrap();
}

// ---- reading large messages part by part
/// `params` under a credential no earlier test on the same port used: the
/// account's folders and connections are cached by settings and credential,
/// and a port can be reused. Each scripted server gives its port a new one.
fn fresh(port: u16) -> Value {
    let mut p = params(port);
    let n = NONCES.lock().unwrap().get(&port).copied().unwrap_or(0);
    p["credential"] = json!(format!("synthetic:secret-{n}"));
    p
}
static NONCES: std::sync::Mutex<std::collections::BTreeMap<u16, u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
fn renew(port: u16) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    NONCES.lock().unwrap().insert(port, n);
}

fn literal(bytes: &[u8]) -> Vec<u8> {
    [format!("{{{}}}\r\n", bytes.len()).as_bytes(), bytes].concat()
}
/// A FETCH reply naming each section with its bytes.
fn sections_reply(uid: u32, sections: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = format!("* 1 FETCH (UID {uid}").into_bytes();
    for (name, bytes) in sections {
        out.extend_from_slice(format!(" BODY[{name}] ").as_bytes());
        out.extend(literal(bytes));
    }
    out.extend_from_slice(b")\r\nO1 OK fetched\r\n");
    out
}
/// A server that greets, then answers each expected command line in order and
/// fails the test on any other.
async fn scripted(steps: Vec<(String, Vec<u8>)>) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    renew(port);
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut w: Wire = BufReader::new(Box::new(stream));
        greeting(&mut w).await;
        for (expected, reply) in steps {
            let got = line(&mut w).await.unwrap();
            assert_eq!(String::from_utf8_lossy(&got), format!("O1 {expected}\r\n"));
            write(&mut w, &reply).await.unwrap();
        }
    });
    (port, peer)
}
fn select_step() -> (String, Vec<u8>) {
    (
        "SELECT \"INBOX\"".into(),
        b"* OK [UIDVALIDITY 1] valid\r\nO1 OK selected\r\n".to_vec(),
    )
}
/// The BODYSTRUCTURE probe an attachment fetch starts with.
fn probe(size: u64, structure: &str) -> (String, Vec<u8>) {
    (
        "UID FETCH 7 (UID RFC822.SIZE BODYSTRUCTURE)".into(),
        format!(
            "* 1 FETCH (UID 7 RFC822.SIZE {size} BODYSTRUCTURE {structure})\r\nO1 OK fetched\r\n"
        )
        .into_bytes(),
    )
}
fn first_round(size: u64, structure: &str) -> (String, Vec<u8>) {
    (
        "UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE)".into(),
        format!("* 1 FETCH (UID 7 FLAGS (\\Seen) INTERNALDATE \"11-Sep-2026 12:00:00 +0000\" RFC822.SIZE {size} BODYSTRUCTURE {structure})\r\nO1 OK fetched\r\n").into_bytes(),
    )
}
/// The bodies of the photos the tests fetch (2, 3 and 4); the rest are 2 MB.
fn photo_body(n: u32) -> &'static [u8] {
    match n {
        2 => b"AAEC",
        3 => b"/9j/AAAA\r\n",
        4 => b"AwQF",
        _ => b"",
    }
}
fn photo_size(n: u32) -> usize {
    match photo_body(n).len() {
        0 => 2_000_000,
        len => len,
    }
}
/// multipart/mixed: a text/html alternative, then ten JPEGs (2..=11).
fn photos() -> String {
    let jpegs: String = (2..=11)
        .map(|n| format!("(\"IMAGE\" \"JPEG\" (\"NAME\" \"{n}.jpg\") NIL NIL \"BASE64\" {} NIL (\"ATTACHMENT\" (\"FILENAME\" \"{n}.jpg\")) NIL NIL)", photo_size(n)))
        .collect();
    format!(
        "(((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"QUOTED-PRINTABLE\" 28 1 NIL NIL NIL NIL)(\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"BASE64\" 28 1 NIL NIL NIL NIL) \"ALTERNATIVE\" (\"BOUNDARY\" \"a\") NIL NIL NIL){jpegs} \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)"
    )
}
const PHOTOS_HEADER: &[u8] = b"From: Ada <ada@example.org>\r\nSubject: Photos\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n";
fn jpeg_head(n: u32) -> Vec<u8> {
    format!("Content-Type: image/jpeg; name=\"{n}.jpg\"\r\nContent-Disposition: attachment; filename=\"{n}.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n").into_bytes()
}
#[tokio::test]
async fn a_large_message_reads_its_text_and_lists_attachments_without_their_bytes() {
    let html = base64::engine::general_purpose::STANDARD.encode("<p>Café photos</p>");
    let heads: Vec<(String, Vec<u8>)> = (2..=11)
        .map(|n| (format!("{n}.MIME"), jpeg_head(n)))
        .collect();
    let mut second: Vec<(&str, &[u8])> = vec![
        ("HEADER", PHOTOS_HEADER),
        ("1.MIME", b"Content-Type: multipart/alternative; boundary=a\r\n\r\n"),
        ("1.1.MIME", b"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n"),
        ("1.2.MIME", b"Content-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"),
    ];
    second.extend(heads.iter().map(|(k, v)| (k.as_str(), v.as_slice())));
    second.push(("1.1", b"Caf=C3=A9 photos attached.\r\n"));
    second.push(("1.2", html.as_bytes()));
    let mime: String = (2..=11).map(|n| format!(" BODY.PEEK[{n}.MIME]")).collect();
    let structure_round = probe(20_000_000, &photos());
    let steps = vec![
        select_step(),
        first_round(20_000_000, &photos()),
        // Every MIME header and the two text parts; not one byte of a JPEG.
        (
            format!(
                "UID FETCH 7 (UID BODY.PEEK[HEADER] BODY.PEEK[1.MIME] BODY.PEEK[1.1.MIME] BODY.PEEK[1.2.MIME]{mime} BODY.PEEK[1.1] BODY.PEEK[1.2])"
            ),
            sections_reply(7, &second),
        ),
        // One attachment: its section only, from the pooled connection.
        select_step(),
        structure_round.clone(),
        (
            "UID FETCH 7 (UID BODY.PEEK[3.MIME] BODY.PEEK[3])".into(),
            sections_reply(7, &[("3.MIME", &jpeg_head(3)), ("3", photo_body(3))]),
        ),
        // Download all: each attachment fetched once, in batches under the
        // response bound.
        select_step(),
        structure_round,
        (
            "UID FETCH 7 (UID BODY.PEEK[2.MIME] BODY.PEEK[2] BODY.PEEK[4.MIME] BODY.PEEK[4])"
                .into(),
            sections_reply(
                7,
                &[
                    ("2.MIME", &jpeg_head(2)),
                    ("2", photo_body(2)),
                    ("4.MIME", &jpeg_head(4)),
                    ("4", photo_body(4)),
                ],
            ),
        ),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    p["full"] = json!(true);
    p["parts"] = json!(true);
    p["progressive"] = json!(false);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    let resource = &result["messages"][0];
    assert_eq!(resource["id"], "1.7:INBOX");
    assert_eq!(resource["sizeEstimate"], 20_000_000);
    assert_eq!(resource["snippet"], "Café photos attached.");
    let prepared = crate::message::content::prepare(resource, 0).unwrap();
    assert_eq!(prepared["body"]["text"], "Café photos attached.\n");
    assert_eq!(prepared["html"], "<p>Café photos</p>");
    assert_eq!(prepared["summary"]["subject"], "Photos");
    assert_eq!(prepared["summary"]["attachmentCount"], 10);
    let files = prepared["attachments"].as_array().unwrap();
    assert_eq!(files.len(), 10);
    for (file, n) in files.iter().zip(2..) {
        assert_eq!(file["attachmentId"], format!("part:{n}"));
        assert_eq!(file["filename"], format!("{n}.jpg"));
        assert_eq!(file["mimeType"], "image/jpeg");
        assert_eq!(file["size"], photo_size(n) / 4 * 3);
    }
    assert!(
        resource["payload"]["parts"][1]["body"]
            .get("data")
            .is_none()
    );
    // The session hands over the locators of the reader's copy.
    let locators = super::locators(resource);
    let mut one = fresh(port);
    one["messageId"] = json!("1.7:INBOX");
    one["attachmentId"] = json!("part:3");
    let data = LOCATORS
        .scope(
            locators.clone(),
            super::super::call("imap.attachment", &one),
        )
        .await
        .unwrap();
    assert_eq!(data, json!({"data":"_9j_AAAA"}));
    let mut all = fresh(port);
    all["messageId"] = json!("1.7:INBOX");
    all["attachmentIds"] = json!(["part:2", "part:4"]);
    let data = LOCATORS
        .scope(locators, super::super::call("imap.attachments", &all))
        .await
        .unwrap();
    assert_eq!(
        data,
        json!({"attachments":[{"attachmentId":"part:2","data":"AAEC"},{"attachmentId":"part:4","data":"AwQF"}]})
    );
    peer.await.unwrap();
}
#[test]
fn attachment_batches_stay_under_the_response_bound() {
    let mb = 1024 * 1024;
    let sizes: std::collections::HashMap<String, u64> = [
        ("2", 3 * mb),
        ("3", 3 * mb),
        ("4", 3 * mb),
        ("5", 30 * mb),
        ("6", mb),
        ("8", u64::MAX),
        ("9", u64::MAX),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    assert_eq!(
        parts::batches(&["2", "3", "4", "5", "6", "7"], &sizes),
        vec![vec!["2", "3"], vec!["4"], vec!["5"], vec!["6"], vec!["7"]],
        "a part over a batch, or of unknown size, goes alone"
    );
    // A server's size never overflows the sum.
    assert_eq!(
        parts::batches(&["8", "9"], &sizes),
        vec![vec!["8"], vec!["9"]]
    );
}
#[tokio::test]
async fn a_text_section_the_server_leaves_out_reads_the_message_whole() {
    let structure = format!(
        "({PLAIN}(\"APPLICATION\" \"PDF\" (\"NAME\" \"a.pdf\") NIL NIL \"BASE64\" 3000000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"a.pdf\")) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)"
    );
    let raw = b"Subject: whole\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\nthe text\r\n--m--\r\n";
    let mut whole = b"* 1 FETCH (UID 7 FLAGS () RFC822.SIZE 3000000 BODY[] ".to_vec();
    whole.extend(literal(raw));
    whole.extend_from_slice(b")\r\nO1 OK fetched\r\n");
    let steps = vec![
        select_step(),
        first_round(3_000_000, &structure),
        (
            "UID FETCH 7 (UID BODY.PEEK[HEADER] BODY.PEEK[1.MIME] BODY.PEEK[2.MIME] BODY.PEEK[1])".into(),
            sections_reply(7, &[
                ("HEADER", b"Subject: whole\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n"),
                ("1.MIME", b"Content-Type: text/plain\r\n\r\n"),
                ("2.MIME", b"Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n"),
            ]),
        ),
        ("UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])".into(), whole),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    p["full"] = json!(true);
    p["parts"] = json!(true);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    assert_eq!(result["messages"][0]["snippet"], "the text");
    peer.await.unwrap();
}
#[tokio::test]
async fn a_large_message_fetches_only_the_pictures_its_html_names() {
    let html: &[u8] = b"<p>Hello <img src=\"cid:logo@x\"></p>";
    let structure = &format!(
        "(((\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" {} 1 NIL NIL NIL NIL)(\"IMAGE\" \"PNG\" NIL \"<logo@x>\" NIL \"BASE64\" 8 NIL (\"INLINE\" NIL) NIL NIL)(\"IMAGE\" \"JPEG\" (\"NAME\" \"photo.jpg\") \"<photo@x>\" NIL \"BASE64\" 2000000 NIL (\"INLINE\" (\"FILENAME\" \"photo.jpg\")) NIL NIL) \"RELATED\" (\"BOUNDARY\" \"r\") NIL NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" 3000000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)",
        html.len()
    );
    let logo_head = b"Content-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Disposition: inline\r\nContent-Transfer-Encoding: base64\r\n\r\n";
    let photo_head = b"Content-Type: image/jpeg; name=photo.jpg\r\nContent-ID: <photo@x>\r\nContent-Disposition: inline; filename=photo.jpg\r\nContent-Transfer-Encoding: base64\r\n\r\n";
    let steps = vec![
        select_step(),
        first_round(5_000_000, structure),
        (
            "UID FETCH 7 (UID BODY.PEEK[HEADER] BODY.PEEK[1.MIME] BODY.PEEK[1.1.MIME] BODY.PEEK[1.2.MIME] BODY.PEEK[1.3.MIME] BODY.PEEK[2.MIME] BODY.PEEK[1.1])".into(),
            sections_reply(7, &[
                ("HEADER", b"Subject: Logo\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n"),
                ("1.MIME", b"Content-Type: multipart/related; boundary=r\r\n\r\n"),
                ("1.1.MIME", b"Content-Type: text/html; charset=utf-8\r\n\r\n"),
                ("1.2.MIME", logo_head),
                ("1.3.MIME", photo_head),
                ("2.MIME", b"Content-Type: application/pdf; name=big.pdf\r\nContent-Disposition: attachment; filename=big.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n"),
                ("1.1", html),
            ]),
        ),
        (
            "UID FETCH 7 (UID BODY.PEEK[1.2])".into(),
            sections_reply(7, &[("1.2", b"iVBORw==")]),
        ),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    p["full"] = json!(true);
    p["parts"] = json!(true);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    let resource = &result["messages"][0];
    let inline = crate::message::content::inline_images(resource);
    assert_eq!(
        inline,
        vec![("logo@x".to_owned(), vec![0x89, b'P', b'N', b'G'])]
    );
    let prepared = crate::message::content::prepare(resource, 0).unwrap();
    let names: Vec<_> = prepared["attachments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["filename"].clone(), a["attachmentId"].clone()))
        .collect();
    assert_eq!(
        names,
        vec![
            (json!("photo.jpg"), json!("part:1.3")),
            (json!("big.pdf"), json!("part:2"))
        ]
    );
    peer.await.unwrap();
}
#[tokio::test]
async fn a_small_message_is_still_read_whole() {
    let raw = b"Subject: small\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\nhi\r\n--m--\r\n";
    let mut whole = b"* 1 FETCH (UID 7 FLAGS () RFC822.SIZE 90 BODY[] ".to_vec();
    whole.extend(literal(raw));
    whole.extend_from_slice(b")\r\nO1 OK fetched\r\n");
    let steps = vec![
        select_step(),
        first_round(
            90,
            &format!("({PLAIN} \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)"),
        ),
        (
            "UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])".into(),
            whole,
        ),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    p["full"] = json!(true);
    p["parts"] = json!(true);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    assert_eq!(result["messages"][0]["snippet"], "hi");
    peer.await.unwrap();
}
fn structure_of(text: &str) -> Option<parts::Part> {
    let rows = nodes(format!("* 1 FETCH (UID 1 BODYSTRUCTURE {text})\r\n").as_bytes()).unwrap();
    parts::structure(&rows[0][3].list()[3])
}
#[test]
fn a_forward_is_one_attachment_whose_inner_files_are_never_fetched() {
    let forward = format!(
        "({PLAIN}(\"MESSAGE\" \"RFC822\" (\"NAME\" \"Fwd.eml\") NIL NIL \"7BIT\" 16000000 (NIL \"Trip\" NIL NIL NIL NIL NIL NIL NIL NIL) ((\"IMAGE\" \"JPEG\" (\"NAME\" \"a.jpg\") NIL NIL \"BASE64\" 8000000 NIL (\"ATTACHMENT\" NIL) NIL NIL)(\"IMAGE\" \"JPEG\" (\"NAME\" \"b.jpg\") NIL NIL \"BASE64\" 8000000 NIL (\"ATTACHMENT\" NIL) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"f\") NIL NIL NIL) 200000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"Fwd.eml\")) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)"
    );
    let root = structure_of(&forward).unwrap();
    assert_eq!(
        parts::sections_of(&root),
        vec![
            ("".into(), "multipart/mixed".into()),
            ("1".into(), "text/plain".into()),
            ("2".into(), "message/rfc822".into()),
        ]
    );
    assert!(!root.needs_whole());
    let sections: std::collections::HashMap<String, Vec<u8>> = [
        ("HEADER", &b"Subject: Fwd: Trip\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n"[..]),
        ("1.MIME", b"Content-Type: text/plain; charset=utf-8\r\n\r\n"),
        ("1", b"See the forwarded mail."),
        ("2.MIME", b"Content-Type: message/rfc822; name=Fwd.eml\r\nContent-Disposition: attachment; filename=Fwd.eml\r\n\r\n"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_vec()))
    .collect();
    let payload = parts::payload(&root, &sections).unwrap();
    let prepared =
        crate::message::content::prepare(&json!({"id":"x","payload":payload}), 0).unwrap();
    assert_eq!(prepared["body"]["text"], "See the forwarded mail.");
    assert_eq!(
        prepared["attachments"],
        json!([{"filename":"Fwd.eml","mimeType":"message/rfc822","size":16000000,"attachmentId":"part:2"}])
    );
    // The same message read whole names the forward with the same locator,
    // so ids handed out before resolve to the same section.
    let raw = "Subject: Fwd: Trip\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee the forwarded mail.\r\n--m\r\nContent-Type: message/rfc822; name=Fwd.eml\r\nContent-Disposition: attachment; filename=Fwd.eml\r\n\r\nSubject: Trip\r\nContent-Type: multipart/mixed; boundary=f\r\n\r\n--f\r\nContent-Type: image/jpeg; name=a.jpg\r\nContent-Disposition: attachment\r\n\r\nAAAA\r\n--f--\r\n\r\n--m--\r\n";
    let whole = crate::message::parse(raw.as_bytes()).unwrap();
    let whole = crate::message::content::prepare(&json!({"id":"x","payload":whole}), 0).unwrap();
    assert_eq!(whole["attachments"][0]["attachmentId"], "part:2");
    assert_eq!(parts::attachment_section("part:2"), Some("2"));
}
#[test]
fn whole_message_ids_map_onto_imap_sections() {
    // The photos fixture read whole: every locator is the part's IMAP section.
    let raw = "Subject: Photos\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n--a\r\nContent-Type: text/plain\r\n\r\nhi\r\n--a\r\nContent-Type: text/html\r\n\r\n<p>hi</p>\r\n--a--\r\n--m\r\nContent-Type: image/jpeg; name=2.jpg\r\nContent-Disposition: attachment; filename=2.jpg\r\n\r\nAAAA\r\n--m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=x.pdf\r\n\r\nAAAA\r\n--m--\r\n";
    let whole = crate::message::parse(raw.as_bytes()).unwrap();
    assert_eq!(whole["parts"][0]["parts"][1]["partId"], "1.2");
    assert_eq!(whole["parts"][1]["body"]["attachmentId"], "part:2");
    assert_eq!(whole["parts"][2]["body"]["attachmentId"], "part:3");
    assert_eq!(parts::attachment_section("part:1.2"), Some("1.2"));
    for bad in [
        "part:",
        "part:0",
        "part:1..2",
        "part:a",
        "2",
        "part:1.2.",
        "part:01",
    ] {
        assert_eq!(parts::attachment_section(bad), None, "{bad}");
    }
}
#[test]
fn single_part_invitations_and_signed_mail_are_read_whole() {
    assert!(
        structure_of(PLAIN).is_none(),
        "a single part has nothing to leave out"
    );
    let invite = format!(
        "({PLAIN}(\"TEXT\" \"CALENDAR\" (\"METHOD\" \"REQUEST\") NIL NIL \"7BIT\" 10 1 NIL NIL NIL NIL) \"ALTERNATIVE\" (\"BOUNDARY\" \"a\") NIL NIL NIL)"
    );
    assert!(structure_of(&invite).unwrap().needs_whole());
    let signed = format!(
        "({PLAIN}(\"APPLICATION\" \"PKCS7-SIGNATURE\" NIL NIL NIL \"BASE64\" 10 NIL NIL NIL NIL) \"SIGNED\" (\"BOUNDARY\" \"s\") NIL NIL NIL)"
    );
    assert!(structure_of(&signed).unwrap().needs_whole());
    assert!(structure_of("(\"TEXT\")").is_none());
}

// ---- review: attachments are checked, bounded and complete

/// A server for several connections in turn: each greets, then answers its
/// expected command lines in order. A reply the client stops reading is fine.
async fn scripted_sessions(
    sessions: Vec<Vec<(String, Vec<u8>)>>,
) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    renew(port);
    let peer = tokio::spawn(async move {
        for (n, steps) in sessions.into_iter().enumerate() {
            let (stream, _) = listener.accept().await.unwrap();
            let mut w: Wire = BufReader::new(Box::new(stream));
            if n == 0 {
                greeting(&mut w).await;
            } else {
                // The account's folders are known: a later connection signs
                // in and asks for its capabilities only.
                write(&mut w, b"* OK ready\r\n").await.unwrap();
                assert!(line(&mut w).await.unwrap().starts_with(b"O1 LOGIN"));
                write(&mut w, b"O1 OK login\r\n").await.unwrap();
                assert_eq!(line(&mut w).await.unwrap(), b"O1 CAPABILITY\r\n");
                write(&mut w, b"* CAPABILITY IMAP4rev1\r\nO1 OK caps\r\n")
                    .await
                    .unwrap();
            }
            for (expected, reply) in steps {
                let got = line(&mut w).await.unwrap();
                assert_eq!(String::from_utf8_lossy(&got), format!("O1 {expected}\r\n"));
                let _ = write(&mut w, &reply).await;
            }
        }
    });
    (port, peer)
}
fn whole_reply(raw: &[u8], size: u64) -> (String, Vec<u8>) {
    let mut whole = format!("* 1 FETCH (UID 7 FLAGS () RFC822.SIZE {size} BODY[] ").into_bytes();
    whole.extend(literal(raw));
    whole.extend_from_slice(b")\r\nO1 OK fetched\r\n");
    (
        "UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])".into(),
        whole,
    )
}
const ONE_PHOTO: &[u8] = b"Subject: s\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\nhi\r\n--m\r\nContent-Type: image/jpeg; name=a.jpg\r\nContent-Disposition: attachment; filename=a.jpg\r\nContent-Transfer-Encoding: base64\r\n\r\nAAEC\r\n--m--\r\n";
fn one_photo_structure(size: usize) -> String {
    format!(
        "({PLAIN}(\"IMAGE\" \"JPEG\" (\"NAME\" \"a.jpg\") NIL NIL \"BASE64\" {size} NIL (\"ATTACHMENT\" (\"FILENAME\" \"a.jpg\")) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)"
    )
}
/// The reader's locator of a.jpg: from a part-by-part read (section 2, six
/// base64 octets) or, with `placement` `None`, from a whole read.
fn a_jpg_from(placement: Option<Placement>) -> std::collections::HashMap<String, Locator> {
    [(
        "part:2".to_owned(),
        Locator {
            filename: "a.jpg".into(),
            mime: "image/jpeg".into(),
            size: 3,
            placement,
        },
    )]
    .into_iter()
    .collect()
}
fn section_two() -> Option<Placement> {
    Some(Placement {
        section: "2".into(),
        encoding: "base64".into(),
        octets: 6,
    })
}
fn a_jpg() -> std::collections::HashMap<String, Locator> {
    a_jpg_from(section_two())
}
#[tokio::test]
async fn a_section_that_is_not_the_file_its_locator_names_is_never_served() {
    let steps = vec![
        // The server's section 2 is another file than the reader's part:2
        // (its own numbering): its bytes are refused, the message read whole.
        select_step(),
        probe(2_000_000, &one_photo_structure(6)),
        (
            "UID FETCH 7 (UID BODY.PEEK[2.MIME] BODY.PEEK[2])".into(),
            sections_reply(
                7,
                &[
                    ("2.MIME", b"Content-Type: image/jpeg; name=b.jpg\r\nContent-Disposition: attachment; filename=b.jpg\r\nContent-Transfer-Encoding: base64\r\n\r\n"),
                    ("2", b"AwQF\r\n"),
                ],
            ),
        ),
        select_step(),
        whole_reply(ONE_PHOTO, 2_000_000),
        // The type the server reports differs: no section is fetched at all.
        select_step(),
        probe(
            2_000_000,
            &one_photo_structure(6).replace("\"IMAGE\" \"JPEG\"", "\"APPLICATION\" \"PDF\""),
        ),
        select_step(),
        whole_reply(ONE_PHOTO, 2_000_000),
        // A copy the whole-message parser numbered is never fetched by
        // section: read whole, and checked by name, type and exact size.
        select_step(),
        whole_reply(ONE_PHOTO, 4000),
        // Without the reader's locators nothing is fetched by section.
        select_step(),
        whole_reply(ONE_PHOTO, 2_000_000),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["messageId"] = json!("1.7:INBOX");
    p["attachmentId"] = json!("part:2");
    for locators in [a_jpg(), a_jpg(), a_jpg_from(None)] {
        let data = LOCATORS
            .scope(locators, super::super::call("imap.attachment", &p))
            .await
            .unwrap();
        assert_eq!(data, json!({"data":"AAEC"}), "a.jpg, from the whole read");
    }
    let data = super::super::call("imap.attachment", &p).await.unwrap();
    assert_eq!(data, json!({"data":"AAEC"}));
    peer.await.unwrap();
}
#[tokio::test]
async fn an_attachment_cut_short_is_never_served_as_the_file() {
    let steps = vec![
        select_step(),
        probe(2_000_000, &one_photo_structure(6)),
        (
            "UID FETCH 7 (UID BODY.PEEK[2.MIME] BODY.PEEK[2])".into(),
            sections_reply(
                7,
                &[
                    ("2.MIME", b"Content-Type: image/jpeg; name=a.jpg\r\nContent-Disposition: attachment; filename=a.jpg\r\nContent-Transfer-Encoding: base64\r\n\r\n"),
                    ("2", b"AAEC"),
                ],
            ),
        ),
        select_step(),
        whole_reply(ONE_PHOTO, 2_000_000),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["messageId"] = json!("1.7:INBOX");
    p["attachmentId"] = json!("part:2");
    let data = LOCATORS
        .scope(a_jpg(), super::super::call("imap.attachment", &p))
        .await
        .unwrap();
    assert_eq!(data, json!({"data":"AAEC"}));
    peer.await.unwrap();
}
#[tokio::test]
async fn download_all_refuses_repeats_and_requests_past_its_bound() {
    let mut p = params(1);
    p["messageId"] = json!("1.7:INBOX");
    p["attachmentIds"] = json!(["part:2", "part:2"]);
    assert_eq!(
        super::super::call("imap.attachments", &p).await,
        Err("invalid_params")
    );
    let ten_mb = 10 * 1024 * 1024;
    let files: String = (2..=4)
        .map(|n| format!("(\"APPLICATION\" \"PDF\" (\"NAME\" \"{n}.pdf\") NIL NIL \"BASE64\" {ten_mb} NIL (\"ATTACHMENT\" (\"FILENAME\" \"{n}.pdf\")) NIL NIL)"))
        .collect();
    let structure = format!("({PLAIN}{files} \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)");
    let (port, peer) = scripted(vec![select_step(), probe(32 * 1024 * 1024, &structure)]).await;
    let mut p = fresh(port);
    p["messageId"] = json!("1.7:INBOX");
    p["attachmentIds"] = json!(["part:2", "part:3", "part:4"]);
    let locators = (2..=4)
        .map(|n| {
            (
                format!("part:{n}"),
                Locator {
                    filename: format!("{n}.pdf"),
                    mime: "application/pdf".into(),
                    size: ten_mb / 4 * 3,
                    placement: Some(Placement {
                        section: n.to_string(),
                        encoding: "base64".into(),
                        octets: ten_mb,
                    }),
                },
            )
        })
        .collect();
    assert_eq!(
        LOCATORS
            .scope(locators, super::super::call("imap.attachments", &p))
            .await,
        Err("imap_attachments_too_large")
    );
    peer.await.unwrap();
}
#[test]
fn a_partial_section_is_never_the_section_and_conflicting_locators_are_dropped() {
    let found = parts::fetched(
        b"* 1 FETCH (UID 7 BODY[1]<0> {3}\r\nabc BODY[2] {2}\r\nde)\r\n",
        7,
    )
    .unwrap();
    assert!(!found.sections.contains_key("1"));
    assert_eq!(found.sections["2"], b"de");
    let resource = json!({"payload":{"parts":[
        {"filename":"a.pdf","mimeType":"application/pdf","body":{"attachmentId":"part:2","size":9}},
        {"filename":"b.pdf","mimeType":"application/pdf","body":{"attachmentId":"part:2","size":9}},
        {"filename":"c.png","mimeType":"Image/PNG","body":{"attachmentId":"part:3","size":4}}
    ]}});
    let found = super::locators(&resource);
    assert!(!found.contains_key("part:2"));
    assert_eq!(found["part:3"].mime, "image/png");
}
#[tokio::test]
async fn a_text_part_cut_short_reads_the_message_whole() {
    let structure = format!(
        "({PLAIN}(\"APPLICATION\" \"PDF\" (\"NAME\" \"a.pdf\") NIL NIL \"BASE64\" 3000000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"a.pdf\")) NIL NIL) \"MIXED\" (\"BOUNDARY\" \"m\") NIL NIL NIL)"
    );
    let raw = b"Subject: whole\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\nthe whole text\r\n--m--\r\n";
    let steps = vec![
        select_step(),
        first_round(3_000_000, &structure),
        (
            "UID FETCH 7 (UID BODY.PEEK[HEADER] BODY.PEEK[1.MIME] BODY.PEEK[2.MIME] BODY.PEEK[1])".into(),
            sections_reply(7, &[
                ("HEADER", b"Subject: whole\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n"),
                ("1.MIME", b"Content-Type: text/plain\r\n\r\n"),
                ("2.MIME", b"Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n"),
                // BODYSTRUCTURE says 12 octets.
                ("1", b"the wh"),
            ]),
        ),
        whole_reply(raw, 3_000_000),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    p["full"] = json!(true);
    p["parts"] = json!(true);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    assert_eq!(result["messages"][0]["snippet"], "the whole text");
    peer.await.unwrap();
}
/// HTML naming two pictures: `big@x` over the inline bound, and `cut@x`,
/// which the server returns short.
fn pictures_steps(size: u64) -> (Vec<(String, Vec<u8>)>, String) {
    let html: &'static [u8] = b"<img src=\"cid:big@x\"><img src=\"cid:cut@x\">";
    let structure = format!(
        "((\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" {} 1 NIL NIL NIL NIL)(\"IMAGE\" \"PNG\" NIL \"<big@x>\" NIL \"BASE64\" 6000000 NIL (\"INLINE\" NIL) NIL NIL)(\"IMAGE\" \"PNG\" NIL \"<cut@x>\" NIL \"BASE64\" 100 NIL (\"INLINE\" NIL) NIL NIL) \"RELATED\" (\"BOUNDARY\" \"r\") NIL NIL NIL)",
        html.len()
    );
    let head = |id: &str| {
        format!("Content-Type: image/png\r\nContent-ID: <{id}>\r\nContent-Disposition: inline\r\nContent-Transfer-Encoding: base64\r\n\r\n").into_bytes()
    };
    let steps = vec![
        select_step(),
        first_round(size, &structure),
        (
            "UID FETCH 7 (UID BODY.PEEK[HEADER] BODY.PEEK[1.MIME] BODY.PEEK[2.MIME] BODY.PEEK[3.MIME] BODY.PEEK[1])".into(),
            sections_reply(7, &[
                ("HEADER", b"Subject: Pictures\r\nContent-Type: multipart/related; boundary=r\r\n\r\n"),
                ("1.MIME", b"Content-Type: text/html; charset=utf-8\r\n\r\n"),
                ("2.MIME", &head("big@x")),
                ("3.MIME", &head("cut@x")),
                ("1", html),
            ]),
        ),
        (
            "UID FETCH 7 (UID BODY.PEEK[3])".into(),
            sections_reply(7, &[("3", b"iVBORw==")]),
        ),
    ];
    (steps, structure)
}
#[tokio::test]
async fn named_pictures_a_part_read_cannot_carry_are_read_whole_or_offered_as_files() {
    // Up to 24 MiB the whole read shows them.
    let (mut steps, _) = pictures_steps(5_000_000);
    steps.push(whole_reply(
        b"Subject: Pictures\r\nContent-Type: text/html\r\n\r\n<p>whole</p>",
        5_000_000,
    ));
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    p["full"] = json!(true);
    p["parts"] = json!(true);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    assert_eq!(result["messages"][0]["snippet"], "whole");
    peer.await.unwrap();
    // Past that, each is a file to open, never a silent gap.
    let (steps, _) = pictures_steps(30_000_000);
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    p["full"] = json!(true);
    p["parts"] = json!(true);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    let resource = &result["messages"][0];
    for (part, section) in [(1, "2"), (2, "3")] {
        let body = &resource["payload"]["parts"][part]["body"];
        assert_eq!(body["unavailable"], true);
        assert_eq!(body["attachmentId"], format!("part:{section}"));
        assert!(body.get("data").is_none());
    }
    let prepared = crate::message::content::prepare(resource, 0).unwrap();
    let ids: Vec<_> = prepared["attachments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["attachmentId"].clone())
        .collect();
    assert_eq!(ids, vec![json!("part:2"), json!("part:3")]);
    assert!(crate::message::content::inline_images(resource).is_empty());
    peer.await.unwrap();
}
#[tokio::test]
async fn a_listing_whose_structures_cannot_be_read_lists_headers() {
    let headers_step = || {
        let raw = "Subject: Plain\r\n\r\n";
        (
            "UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE MESSAGE-ID REPLY-TO LIST-UNSUBSCRIBE)])".to_owned(),
            format!("* 7 FETCH (UID 7 FLAGS () BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{raw})\r\nO1 OK fetched\r\n", raw.len()).into_bytes(),
        )
    };
    let rows = format!(
        "UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE {})",
        row_items()
    );
    // A structure line past the line bound: that connection is mid-reply and
    // is dropped; a fresh one lists the headers.
    let huge = format!(
        "* 7 FETCH (UID 7 FLAGS () BODYSTRUCTURE (\"TEXT\" \"PLAIN\" (\"NAME\" \"{}\") NIL NIL \"7BIT\" 1 1 NIL NIL NIL NIL))\r\nO1 OK fetched\r\n",
        "x".repeat(70_000)
    );
    // A structure nested past the parser's depth, on a reply read whole: the
    // same connection lists the headers.
    let deep = format!(
        "* 7 FETCH (UID 7 FLAGS () BODYSTRUCTURE {}\"TEXT\"{})\r\nO1 OK fetched\r\n",
        "(".repeat(80),
        ")".repeat(80)
    );
    let (port, peer) = scripted_sessions(vec![
        vec![select_step(), (rows.clone(), huge.into_bytes())],
        vec![
            select_step(),
            headers_step(),
            select_step(),
            (rows, deep.into_bytes()),
            select_step(),
            headers_step(),
        ],
    ])
    .await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    for _ in 0..2 {
        let result = super::super::call("imap.messages", &p).await.unwrap();
        assert_eq!(
            result["messages"][0]["payload"]["headers"][0]["value"],
            "Plain"
        );
        assert_eq!(result["messages"][0]["snippet"], "");
    }
    peer.await.unwrap();
}

// ---- review 3: provenance, inline pictures, whole bodies, budgets, framing

fn picture_head(id: &str) -> Vec<u8> {
    format!("Content-Type: image/png\r\nContent-ID: <{id}>\r\nContent-Disposition: inline\r\nContent-Transfer-Encoding: base64\r\n\r\n").into_bytes()
}
#[tokio::test]
async fn a_picture_the_reader_could_not_show_downloads_by_its_section() {
    let (mut steps, structure) = pictures_steps(30_000_000);
    let picture = "A".repeat(100);
    steps.extend([
        select_step(),
        probe(30_000_000, &structure),
        (
            "UID FETCH 7 (UID BODY.PEEK[3.MIME] BODY.PEEK[3])".into(),
            sections_reply(
                7,
                &[
                    ("3.MIME", &picture_head("cut@x")),
                    ("3", picture.as_bytes()),
                ],
            ),
        ),
    ]);
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["ids"] = json!(["1.7:INBOX"]);
    p["full"] = json!(true);
    p["parts"] = json!(true);
    let result = super::super::call("imap.messages", &p).await.unwrap();
    let resource = &result["messages"][0];
    assert_eq!(resource["numbering"], "sections");
    let locators = super::locators(resource);
    assert_eq!(
        locators["part:3"].placement,
        Some(Placement {
            section: "3".into(),
            encoding: "base64".into(),
            octets: 100
        })
    );
    let mut one = fresh(port);
    one["messageId"] = json!("1.7:INBOX");
    one["attachmentId"] = json!("part:3");
    let data = LOCATORS
        .scope(locators, super::super::call("imap.attachment", &one))
        .await
        .unwrap();
    // 75 zero bytes, exactly what the section holds.
    assert_eq!(data, json!({ "data": "A".repeat(100) }));
    peer.await.unwrap();
}
#[test]
fn the_whole_read_serves_a_section_numbered_file_only_when_one_part_fits() {
    let part = |name: &str, data: &str, size: u64| json!({"filename":name,"mimeType":"image/jpeg","headers":[{"name":"Content-Transfer-Encoding","value":"base64"}],"body":{"size":size,"data":data,"attachmentId":"part:9"},"parts":[]});
    let section = a_jpg();
    let locator = section.get("part:2");
    // Found by name, type and size, whatever the whole parser numbered it.
    let payload = json!({"parts":[part("b.jpg","Ymo",2), part("a.jpg","AAEC",3)]});
    assert_eq!(super::whole_part(&payload, "part:2", locator), Some("AAEC"));
    // Two parts that both fit: neither is served.
    let payload = json!({"parts":[part("a.jpg","AwQF",3), part("a.jpg","AAEC",3)]});
    assert_eq!(super::whole_part(&payload, "part:2", locator), None);
    // A whole-parser locator needs its own id and the exact size.
    let whole = a_jpg_from(None);
    let mut exact = part("a.jpg", "AAEC", 3);
    exact["body"]["attachmentId"] = json!("part:2");
    let payload = json!({"parts":[exact.clone()]});
    assert_eq!(
        super::whole_part(&payload, "part:2", whole.get("part:2")),
        Some("AAEC")
    );
    let mut bigger = exact.clone();
    bigger["body"]["size"] = json!(4);
    let payload = json!({"parts":[bigger]});
    assert_eq!(
        super::whole_part(&payload, "part:2", whole.get("part:2")),
        None
    );
    // Two transfer encodings: never served.
    let mut twice = exact;
    twice["headers"] = json!([
        {"name":"Content-Transfer-Encoding","value":"base64"},
        {"name":"Content-Transfer-Encoding","value":"quoted-printable"}
    ]);
    let payload = json!({"parts":[twice]});
    assert_eq!(
        super::whole_part(&payload, "part:2", whole.get("part:2")),
        None
    );
    assert_eq!(super::single_encoding(&[]), Some("7bit".into()));
}
#[test]
fn only_a_section_numbered_copy_with_its_placement_gives_placements() {
    let file = json!({"filename":"a.pdf","mimeType":"application/pdf","body":{"attachmentId":"part:2","size":9,"wire":{"section":"2","encoding":"base64","octets":12}}});
    let bare = json!({"filename":"b.pdf","mimeType":"application/pdf","body":{"attachmentId":"part:3","size":9}});
    let sections =
        super::locators(&json!({"numbering":"sections","payload":{"parts":[file, bare]}}));
    assert_eq!(sections["part:2"].placement.as_ref().unwrap().octets, 12);
    // A section-numbered part without its placement is trusted for nothing.
    assert!(!sections.contains_key("part:3"));
    // A whole read's copy (or an older one) has no placements at all.
    let whole = super::locators(&json!({"payload":{"parts":[file]}}));
    assert_eq!(whole["part:2"].placement, None);
}
#[tokio::test]
async fn a_section_with_two_transfer_encodings_is_never_served() {
    let steps = vec![
        select_step(),
        probe(2_000_000, &one_photo_structure(6)),
        (
            "UID FETCH 7 (UID BODY.PEEK[2.MIME] BODY.PEEK[2])".into(),
            sections_reply(
                7,
                &[
                    ("2.MIME", b"Content-Type: image/jpeg; name=a.jpg\r\nContent-Disposition: attachment; filename=a.jpg\r\nContent-Transfer-Encoding: quoted-printable\r\nContent-Transfer-Encoding: base64\r\n\r\n"),
                    ("2", b"AwQF\r\n"),
                ],
            ),
        ),
        select_step(),
        whole_reply(ONE_PHOTO, 2_000_000),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["messageId"] = json!("1.7:INBOX");
    p["attachmentId"] = json!("part:2");
    let data = LOCATORS
        .scope(a_jpg(), super::super::call("imap.attachment", &p))
        .await
        .unwrap();
    assert_eq!(data, json!({"data":"AAEC"}), "a.jpg from the whole read");
    peer.await.unwrap();
}
#[tokio::test]
async fn a_whole_message_cut_short_or_partial_serves_no_file() {
    let cut = &ONE_PHOTO[..ONE_PHOTO.len() - 8];
    let mut partial = b"* 1 FETCH (UID 7 FLAGS () RFC822.SIZE 4000 BODY[]<0> ".to_vec();
    partial.extend(literal(ONE_PHOTO));
    partial.extend_from_slice(b")\r\nO1 OK fetched\r\n");
    let steps = vec![
        // Shorter than RFC822.SIZE, and its closing delimiter is missing.
        select_step(),
        whole_reply(cut, 4000),
        // Answered as a part of the message.
        select_step(),
        (
            "UID FETCH 7 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])".into(),
            partial,
        ),
        // Exactly RFC822.SIZE octets: served.
        select_step(),
        whole_reply(ONE_PHOTO, ONE_PHOTO.len() as u64),
    ];
    let (port, peer) = scripted(steps).await;
    let mut p = fresh(port);
    p["messageId"] = json!("1.7:INBOX");
    p["attachmentId"] = json!("part:2");
    let whole = || a_jpg_from(None);
    assert_eq!(
        LOCATORS
            .scope(whole(), super::super::call("imap.attachment", &p))
            .await,
        Err("imap_message_incomplete")
    );
    assert!(
        LOCATORS
            .scope(whole(), super::super::call("imap.attachment", &p))
            .await
            .is_err()
    );
    assert_eq!(
        LOCATORS
            .scope(whole(), super::super::call("imap.attachment", &p))
            .await
            .unwrap(),
        json!({"data":"AAEC"})
    );
    peer.await.unwrap();
}
#[tokio::test]
async fn one_large_file_fits_its_own_budget_but_not_a_batchs() {
    // About 21 MiB decoded: 28 MiB of base64 on the wire.
    let octets = 28 * 1024 * 1024;
    let body = vec![b'A'; octets];
    let structure = one_photo_structure(octets);
    let steps = vec![
        select_step(),
        probe(30 * 1024 * 1024, &structure),
        (
            "UID FETCH 7 (UID BODY.PEEK[2.MIME] BODY.PEEK[2])".into(),
            sections_reply(
                7,
                &[
                    ("2.MIME", b"Content-Type: image/jpeg; name=a.jpg\r\nContent-Disposition: attachment; filename=a.jpg\r\nContent-Transfer-Encoding: base64\r\n\r\n"),
                    ("2", &body),
                ],
            ),
        ),
    ];
    let (port, peer) = scripted(steps).await;
    let locators: std::collections::HashMap<String, Locator> = [(
        "part:2".to_owned(),
        Locator {
            filename: "a.jpg".into(),
            mime: "image/jpeg".into(),
            size: octets as u64 / 4 * 3,
            placement: Some(Placement {
                section: "2".into(),
                encoding: "base64".into(),
                octets: octets as u64,
            }),
        },
    )]
    .into_iter()
    .collect();
    let mut p = fresh(port);
    p["messageId"] = json!("1.7:INBOX");
    p["attachmentId"] = json!("part:2");
    let data = LOCATORS
        .scope(locators, super::super::call("imap.attachment", &p))
        .await
        .unwrap();
    assert_eq!(data["data"].as_str().unwrap().len(), octets);
    peer.await.unwrap();
}
#[tokio::test]
async fn a_reply_that_breaks_off_is_never_reused() {
    let (port, peer) = scripted_sessions(vec![
        vec![
            select_step(),
            probe(2_000_000, &one_photo_structure(6)),
            (
                "UID FETCH 7 (UID BODY.PEEK[2.MIME] BODY.PEEK[2])".into(),
                b"* 1 FETCH (UID 7 BODY[2.MIME] {1x}\r\n".to_vec(),
            ),
        ],
        // The whole read runs on a fresh connection, not the broken one.
        vec![select_step(), whole_reply(ONE_PHOTO, 2_000_000)],
    ])
    .await;
    let mut p = fresh(port);
    p["messageId"] = json!("1.7:INBOX");
    p["attachmentId"] = json!("part:2");
    let data = LOCATORS
        .scope(a_jpg(), super::super::call("imap.attachment", &p))
        .await
        .unwrap();
    assert_eq!(data, json!({"data":"AAEC"}));
    peer.await.unwrap();
}
