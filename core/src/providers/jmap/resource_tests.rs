use super::*;
use std::io::Write;

/// Execute the original JS resource functions against synthetic fixtures, so
/// parity covers actual provider behavior rather than a second Rust expected value.
fn oracle(input: &Value) -> Value {
    let script = r#"
const {load}=require('./tests/oracles/ui/tests/load');
const P=load('providers/JmapProtocol.js');
const T=load('providers/JmapThreads.js');
const f=JSON.parse(require('fs').readFileSync(0,'utf8'));
let v;
if(f.op==='get') v=P.emailGet(f.account,f.ids,f.full);
if(f.op==='message') v=P.toMessage(f.email,f.roles,f.full);
if(f.op==='part') v=P.toPart(f.part,f.values,f.depth||0);
if(f.op==='truncated') v=P.truncatedParts(f.email);
if(f.op==='substitute') {v={done:P.substitutePart(f.payload,f.part,f.data),payload:f.payload};}
if(f.op==='threads') v=T.threadBlocks(f.reps,f.threads,f.members,f.roles,f.query);
process.stdout.write(JSON.stringify(v));
"#;
    let mut child = std::process::Command::new("node")
        .arg("-e")
        .arg(script)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn email() -> Value {
    json!({"id":" e1 ","threadId":"thread","receivedAt":"2026-09-11T09:10:11.123Z","size":501,
      "subject":" Hello ","preview":"<3 & >", "from":[{"email":"ada@example.org","name":"Ada, A."},{"email":"雪@example.org","name":"雪"}],
      "to":[{"email":"to@example.org"}],"cc":[],"messageId":["id@example.org","<wrapped>"],"references":["old"],
      "header:Date":" Fri, 11 Sep 2026 09:10:11 +0000", "header:List-Unsubscribe:asRaw":" <https://example.org/remove>",
      "headers":[{"name":"Subject","value":"wrong subject"},{"name":"Reply-To","value":" reply@example.org"},{"name":"","value":"ignored"}],
      "keywords":{"$flagged":true,"$draft":false},"mailboxIds":{"in":true,"sent":true,"trash":false},
      "bodyStructure":{"partId":"root","type":"multipart/mixed","subParts":[
        {"partId":"text","type":"text/plain","charset":"iso-8859-1","blobId":"textBlob","size":999},
        {"partId":"file","type":"text/plain","charset":"windows-1252","name":"notes.txt","blobId":"fileBlob","size":19,"cid":"cid","headers":[{"name":"Content-ID","value":" <cid>"}]}]},
      "bodyValues":{"text":{"value":"Hi 雪\nsecond","isTruncated":true,"isEncodingProblem":true}}})
}
fn roles() -> Value {
    json!({"inbox":"in","sent":"sent","trash":"trash","junk":"junk","drafts":"drafts"})
}
#[test]
fn real_js_message_and_part_golden_parity() {
    for full in [false, true] {
        let e = email();
        let roles = roles();
        assert_eq!(
            to_message(&e, &roles, full),
            oracle(&json!({"op":"message","email":e,"roles":roles,"full":full}))
        );
    }
    for e in [
        Value::Null,
        json!({}),
        json!({"receivedAt":"not a date","size":-2,"bodyStructure":{}}),
    ] {
        assert_eq!(
            to_message(&e, &roles(), true),
            oracle(&json!({"op":"message","email":e,"roles":roles(),"full":true}))
        );
    }
    let e = email();
    assert_eq!(
        to_part(&e["bodyStructure"], &e["bodyValues"], 0),
        oracle(&json!({"op":"part","part":e["bodyStructure"],"values":e["bodyValues"]}))
    );
}
#[test]
fn truncation_repair_retains_blob_charset_and_actual_octet_count() {
    let e = email();
    let parts = truncated_parts(&e);
    assert_eq!(json!(parts), oracle(&json!({"op":"truncated","email":e})));
    assert_eq!(parts.len(), 1);
    let mut payload = to_message(&e, &roles(), true)["payload"].clone();
    let expected =
        oracle(&json!({"op":"substitute","payload":payload,"part":parts[0],"data":"6Q=="}));
    let done = substitute_part(&mut payload, &parts[0], "6Q==");
    assert_eq!(json!({"done":done,"payload":payload}), expected);
    assert_eq!(payload["parts"][0]["body"]["size"], 1);
    assert_eq!(
        payload["parts"][0]["mimeType"],
        "text/plain; charset=iso-8859-1"
    );
    assert!(!substitute_part(
        &mut payload,
        &json!({"partId":"missing"}),
        "YQ"
    ));
}
#[test]
fn bounded_mime_depth_matches_js_and_never_walks_attacker_stack() {
    let mut part = json!({"partId":"deep","type":"text/plain","blobId":"deepBlob"});
    for _ in 0..40 {
        part = json!({"type":"multipart/mixed","subParts":[part]});
    }
    let values = json!({"deep":{"value":"hidden","isTruncated":true}});
    assert_eq!(
        to_part(&part, &values, 0),
        oracle(&json!({"op":"part","part":part,"values":values}))
    );
    assert!(truncated_parts(&json!({"bodyStructure":part,"bodyValues":values})).is_empty());
}
#[test]
fn conversation_members_match_js_in_inbox_and_trash() {
    let reps = json!([{"id":"one","threadId":"thread"}]);
    let threads = json!({"thread":["one","reply","trashed","missing","junked"]});
    let members = json!({"one":{"id":"one","mailboxIds":{"in":true},"keywords":{"$seen":true}},
      "reply":{"id":"reply","mailboxIds":{"sent":true},"keywords":{"$flagged":true}},
      "trashed":{"id":"trashed","mailboxIds":{"trash":true},"keywords":{}},
      "junked":{"id":"junked","mailboxIds":{"junk":true},"keywords":{}}});
    for (query, viewed) in [
        ("inbox", "in"),
        ("trash", "trash"),
        ("junk", "junk"),
        ("", ""),
    ] {
        // The member cards are ours (the JS oracle has none): compared apart.
        let mut ours = thread_blocks(&reps, &threads, &members, &roles(), viewed);
        for block in ours.as_object_mut().unwrap().values_mut() {
            block.as_object_mut().unwrap().remove("members");
        }
        assert_eq!(
            ours,
            oracle(
                &json!({"op":"threads","reps":reps,"threads":threads,"members":members,"roles":roles(),"query":{"role":query,"text":if query.is_empty() { "hello" } else { "" }}})
            ),
            "query {query}"
        );
    }
}

#[test]
fn a_conversation_carries_its_members_cards_oldest_first() {
    let reps = json!([{"id":"two","threadId":"t"}]);
    let threads = json!({"t":["one","two"]});
    let members = json!({
        "one":{"id":"one","mailboxIds":{"in":true},"keywords":{"$seen":true},
            "from":[{"name":"Ada\u{7}","email":"ada@example.com"}],"subject":"Plan","preview":"First\nline","receivedAt":"2026-01-02T03:04:05Z"},
        "two":{"id":"two","mailboxIds":{"sent":true},"keywords":{"$flagged":true},
            "from":[{"name":"Me","email":"me@example.com"}],"subject":"Re: Plan","preview":"Reply","receivedAt":"2026-01-03T00:00:00Z"}});
    let blocks = thread_blocks(&reps, &threads, &members, &roles(), "in");
    let cards = blocks["two"]["members"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0]["id"], "one");
    assert_eq!(cards[0]["from"], json!({"name":"Ada","email":"ada@example.com"}));
    assert_eq!(cards[0]["snippet"], "First line");
    assert_eq!(cards[0]["dateMs"], 1_767_323_045_000_i64);
    assert_eq!(cards[0]["unread"], false);
    assert_eq!(cards[1]["isSent"], true);
    assert_eq!(cards[1]["starred"], true);
    assert_eq!(cards[1]["unread"], true);
}

#[test]
fn requested_properties_match_js_without_inlining_text_attachments() {
    for full in [false, true] {
        let ids = vec!["one".to_owned(), "two".to_owned()];
        let result = email_get(" account ", &ids, full);
        assert_eq!(
            result,
            oracle(&json!({"op":"get","account":" account ","ids":ids,"full":full}))
        );
        assert!(result.get("fetchAllBodyValues").is_none());
        assert!(result.get("maxBodyValueBytes").is_none());
    }
}

#[test]
fn refuses_duplicate_body_value_amplification_before_building_mime() {
    let leaves = vec![json!({"partId":"same","type":"text/plain"}); 512];
    let email = json!({"bodyStructure":{"type":"multipart/mixed","subParts":leaves},"bodyValues":{"same":{"value":"x".repeat(65536)}}});
    assert!(serde_json::to_vec(&email).unwrap().len() < 100_000);
    // Were construction allowed, the same small source would emit over44MiB
    // of base64 strings. Reject from sizes alone before encoding any of them.
    assert_eq!(
        validate_budget(&email, true),
        Err("jmap_response_too_large")
    );
    assert_eq!(validate_budget(&email, false), Ok(()));
    let numeric = json!({"bodyStructure":{"type":"text/plain","partId":1},"bodyValues":{"1":{"value":"x".repeat(25*1024*1024)}}});
    assert_eq!(
        validate_budget(&numeric, true),
        Err("jmap_response_too_large")
    );
}

#[test]
fn bounds_nodes_and_structural_expansion_but_allows_realistic_bodies() {
    let many = json!({"bodyStructure":{"type":"multipart/mixed","subParts":vec![json!({});4096]}});
    assert_eq!(validate_budget(&many, true), Err("jmap_response_too_large"));
    let large = json!({"bodyStructure":{"partId":"text","type":"text/plain"},"bodyValues":{"text":{"value":"x".repeat(12*1024*1024)}}});
    assert_eq!(validate_budget(&large, true), Ok(()));
    let preview = json!({"preview":"&".repeat(6*1024*1024)});
    assert_eq!(
        validate_budget(&preview, false),
        Err("jmap_response_too_large")
    );
    assert_eq!(validate_budget(&email(), true), Ok(()));
}

#[test]
fn a_header_only_row_carries_the_attachments_jmap_lists() {
    let mut e = email();
    e["hasAttachment"] = json!(true);
    e["attachments"] = json!([
        {"partId":"1","type":"application/pdf","name":"a.pdf","disposition":"attachment"},
        {"partId":"2","type":"image/png","name":"logo.png","cid":"logo@x","disposition":"inline"},
        {"partId":"3","type":"image/jpeg","name":"photo.jpg","disposition":"inline"},
        {"partId":"4","type":"text/csv","name":"b.csv"},
        {"partId":"5","type":"application/zip"}
    ]);
    let mut message = to_message(&e, &roles(), false);
    attachment_hint(&e, &mut message);
    let summary = crate::message::content::summarize(&message, 0).unwrap();
    assert_eq!(summary["attachmentCount"], 4);
    assert_eq!(
        summary["attachments"],
        json!([{"filename":"a.pdf","mimeType":"application/pdf"},{"filename":"photo.jpg","mimeType":"image/jpeg"},{"filename":"b.csv","mimeType":"text/csv"}])
    );
    // `hasAttachment` alone says at least one.
    let mut bare = email();
    bare["hasAttachment"] = json!(true);
    let mut message = to_message(&bare, &roles(), false);
    attachment_hint(&bare, &mut message);
    assert_eq!(message["attachmentCount"], 1);
    let mut none = to_message(&email(), &roles(), false);
    attachment_hint(&email(), &mut none);
    assert!(none.get("attachmentCount").is_none());
    assert!(row_properties().contains(&"attachments"));
    assert!(!LIST_PROPERTIES.contains(&"attachments"));
}
