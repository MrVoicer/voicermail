//! A mailbox request translates the owner's words to one bounded suggestion.
//! The model gets no mail, account identifier, message IDs or tools. Only the
//! app can resolve names and select concrete messages for human approval.
use serde_json::{Value, json};

pub(super) fn validate(v: &Value) -> bool {
    v.as_object().is_some_and(|o| o.len() == 4)
        && matches!(
            v["mailbox"].as_str(),
            Some("gmail" | "imap" | "outlook" | "jmap" | "m365" | "hey")
        )
        && v["accountId"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_control))
        && v["selectionCount"].as_u64().is_some_and(|n| n <= 20)
        && v["prompt"].as_str().is_some_and(|s| s.len() <= 4096)
}

pub(super) fn prompt(v: &Value) -> String {
    let syntax = match v["mailbox"].as_str() {
        Some("gmail") => {
            "Use a Gmail search query, including Gmail operators when useful. Use braces for alternatives, after:YYYY/MM/DD and before:YYYY/MM/DD for dates. Gmail supports labels."
        }
        Some("imap" | "outlook") => {
            "Use plain search text, optionally prefixed with from:address or to:address. Labels are unavailable."
        }
        _ => "Use short plain search text without operators. Labels are unavailable.",
    };
    let request = json!({"today":chrono::Local::now().format("%Y-%m-%d").to_string(),
        "selectionCount":v["selectionCount"],"request":v["prompt"]});
    format!(
        r#"Translate the owner's request to a mailbox suggestion. Do not access mail or tools or claim that anything happened. Return exactly one JSON object, no markdown. {syntax}
Choose exactly one form:
{{"action":"search","query":"..."}} to find matching messages across the account.
{{"action":"create","label":"..."}} to create a Gmail label alone.
{{"action":"label","query":"...","label":"..."}} to add a Gmail label to search matches, creating it if needed.
{{"action":"selected","label":"..."}} to label only the selected messages when selectionCount is positive.
{{"action":"rule","field":"subject","contains":"...","label":"..."}} only for explicitly requested automatic labeling of future Gmail arrivals. field must be subject or from. contains is one literal substring, never a query.
{{"action":"clarify","question":"..."}} when unclear or unsupported.
Never guess a message ID or an account. Never suggest deleting, moving or sending. For questions about mail, suggest a search so the owner can choose results for analysis. Never substitute a broad query for a missing selection.
Owner request as JSON:
{request}"#
    )
}

// Only completed answers enter here. Unknown fields (including IDs and
// approval flags), invisible controls and empty criteria invalidate a plan.
pub(super) fn plan(output: &str, context: &Value) -> Option<Value> {
    if output.len() > 8192 || !validate(context) {
        return None;
    }
    let raw = output.trim();
    let raw = raw
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(raw);
    let v: Value = serde_json::from_str(raw).ok()?;
    let gmail = context["mailbox"] == "gmail";
    let fields: &[(&str, usize)] = match v["action"].as_str()? {
        "search" => &[("query", 512)],
        "clarify" => &[("question", 250)],
        "create" if gmail => &[("label", 100)],
        "selected" if gmail && context["selectionCount"].as_u64()? > 0 => &[("label", 100)],
        "label" if gmail => &[("query", 512), ("label", 100)],
        "rule" if gmail && matches!(v["field"].as_str(), Some("from" | "subject")) => {
            &[("field", 7), ("contains", 128), ("label", 100)]
        }
        _ => return None,
    };
    if v.as_object()?.len() != fields.len() + 1 {
        return None;
    }
    for &(key, limit) in fields {
        let s = v[key].as_str()?;
        if s.trim() != s
            || s.is_empty()
            || s.chars().count() > limit
            || s.chars().any(|c| {
                c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return None;
        }
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailbox_requests_cannot_carry_mail_or_choose_targets() {
        let mut request = json!({"mailbox":"gmail","selectionCount":1,"accountId":"private@example.org","prompt":"Label this Work"});
        assert!(super::super::jobs::validate_payload(&request).is_ok());
        assert!(!prompt(&request).contains("private@example.org"));
        for key in [
            "message",
            "messageId",
            "messages",
            "draft",
            "parent",
            "envelope",
            "events",
        ] {
            request[key] = json!("data");
            assert!(super::super::jobs::validate_payload(&request).is_err());
            request.as_object_mut().unwrap().remove(key);
        }
        let selected = r#"{"action":"selected","label":"Work"}"#;
        assert!(plan(selected, &request).is_some());
        request["selectionCount"] = json!(0);
        assert!(plan(selected, &request).is_none());
        for bad in [
            r#"{"action":"search","query":" "}"#,
            r#"{"action":"label","label":"Work","query":"x","ids":["m1"]}"#,
            r#"{"action":"create","label":"Work","approved":true}"#,
            r#"{"action":"label","label":"Work","query":"x","accountId":"other"}"#,
            r#"{"action":"rule","label":"Work","field":"body","contains":"x"}"#,
            r#"{"action":"search","query":"x\r\ny"}"#,
            r#"{"action":"send"}"#,
        ] {
            assert!(plan(bad, &request).is_none(), "{bad}");
        }
        let assign = r#"{"action":"label","label":"Work","query":"from:alice"}"#;
        assert!(plan(assign, &request).is_some());
        request["mailbox"] = json!("imap");
        assert!(plan(assign, &request).is_none());
        assert!(plan(r#"{"action":"search","query":"from:alice"}"#, &request).is_some());
    }
}
