//! `gmail.threads`: one page of native Gmail conversations, each a list-row
//! summary of its newest eligible member plus the conversation's members.
//!
//! The page's order comes from `messages.list` (newest first: each
//! conversation where its newest listed message falls, as Gmail on the web
//! sorts; `threads.list` would place it by its first message instead).
//! Membership comes from Gmail's own thread (`threads.get` with
//! `format=metadata`), so counts are whole. A conversation also on an earlier
//! page answers the same row again; the list keeps one. No body is ever
//! requested.
use serde_json::{Value, json};
use std::collections::HashSet;

/// Headers each member needs for its row and its reply identity.
pub(super) const METADATA_HEADERS: &[&str] = &[
    "From",
    "To",
    "Cc",
    "Subject",
    "Date",
    "Message-ID",
    "In-Reply-To",
    "References",
    "Content-Type",
];

/// Messages per page read in full for their attachments' names (each
/// `messages.get` with `format=full` costs [`FULL_GET_COST`]); the rest of a
/// page's conversations with attachments show a bare paperclip until a later
/// page load names them. Names are kept for the session, so each message is
/// read once.
pub(super) const FILES_PER_PAGE: usize = 6;

/// Quota units for `messages.get` with `format=full`.
pub(super) const FULL_GET_COST: u32 = 60;

/// Whether a metadata answer's message is `multipart/mixed`: what a message
/// with attachments is (Gmail's metadata carries the top-level type, never
/// the parts). Some mixed messages hold only inline parts; the full read
/// that names the files settles it.
pub(super) fn mixed(message: &Value) -> bool {
    let payload = &message["payload"];
    let top = text(&payload["mimeType"]);
    let header = payload["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|h| text(&h["name"]).eq_ignore_ascii_case("content-type"))
        .map_or("", |h| text(&h["value"]));
    [top, header]
        .iter()
        .any(|t| t.trim().to_ascii_lowercase().starts_with("multipart/mixed"))
}

/// `threads.get` calls in flight per account for one page.
pub(super) const CONCURRENCY: usize = 4;

/// Quota units Google charges for `threads.get` with `format=metadata`
/// (120 with `format=full`). `messages.list` costs 5 and is charged by
/// `quota_cost("gmail.threads")`. Source: Gmail API usage limits,
/// developers.google.com/workspace/gmail/api/reference/quota.
pub(super) const THREAD_GET_COST: u32 = 40;

/// The most members one conversation may carry into a response.
const MAX_MEMBERS: usize = 500;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn date_ms(message: &Value) -> i64 {
    match &message["internalDate"] {
        Value::String(s) => s.trim().parse().unwrap_or(0),
        Value::Number(n) => n.as_i64().unwrap_or(0),
        _ => 0,
    }
    .max(0)
}

fn labels(message: &Value) -> Vec<&str> {
    message["labelIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Which excluded mailboxes a Gmail query is itself about: a member in Trash
/// or Spam belongs to the conversation only when the listing is of that
/// mailbox (`in:trash`, `label:spam`, or `in:anywhere` not narrowed by
/// `-in:trash`). Matches the JMAP rule for collapsed listings.
pub(super) fn included_mailboxes(query: &str) -> (bool, bool) {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let has = |t: &str| tokens.iter().any(|token| token == t);
    let anywhere = has("in:anywhere") || has("label:anywhere");
    let wants = |name: &str| {
        let positive = has(&format!("in:{name}")) || has(&format!("label:{name}"));
        let negative = has(&format!("-in:{name}")) || has(&format!("-label:{name}"));
        !negative && (positive || anywhere)
    };
    (wants("trash"), wants("spam"))
}

/// Whether `name` says no more than the address it belongs to: empty, or
/// the local part `content::address` names a bare address after.
fn placeholder(name: &str, email: &str) -> bool {
    name.is_empty()
        || email
            .split_once('@')
            .is_some_and(|(local, _)| name == local)
}

fn member(message: &Value, now: i64) -> Result<Value, &'static str> {
    let summary = crate::message::content::summarize(message, now)?;
    let from = &summary["from"];
    let tags = labels(message);
    Ok(json!({
        "id": summary["id"],
        "from": {"name": text(&from["name"]), "email": text(&from["email"])},
        "subject": summary["subject"],
        "snippet": summary["snippet"],
        "dateMs": date_ms(message),
        "unread": tags.contains(&"UNREAD"),
        "starred": tags.contains(&"STARRED"),
        "isSent": tags.contains(&"SENT"),
        "isDraft": tags.contains(&"DRAFT"),
        "labelIds": tags,
    }))
}

/// One conversation as a list row, from a `threads.get` metadata answer;
/// `None` when no member of it belongs in this listing.
/// `include` is `included_mailboxes(query)`.
pub(super) fn conversation(
    thread: &Value,
    include: (bool, bool),
    now: i64,
) -> Result<Option<Value>, &'static str> {
    let id = text(&thread["id"]).trim();
    let messages = thread["messages"]
        .as_array()
        .ok_or("gmail_invalid_response")?;
    if id.is_empty() || messages.is_empty() {
        return Err("gmail_invalid_response");
    }
    if messages.len() > MAX_MEMBERS {
        return Err("gmail_thread_too_large");
    }
    let mut ordered: Vec<(usize, &Value)> = Vec::with_capacity(messages.len());
    let mut seen = HashSet::new();
    for (index, message) in messages.iter().enumerate() {
        let message_id = text(&message["id"]);
        if message_id.is_empty() || !message.is_object() {
            return Err("gmail_invalid_response");
        }
        // A thread that names one message twice is answered once.
        if seen.insert(message_id) {
            ordered.push((index, message));
        }
    }
    // Chronological, oldest first; Gmail's own order breaks ties.
    ordered.sort_by_key(|(index, message)| (date_ms(message), *index));
    let (trash, spam) = include;
    let mut members = Vec::new();
    let mut member_ids = Vec::new();
    let mut drafts = Vec::new();
    let mut participants: Vec<Value> = Vec::new();
    let mut representative: Option<&Value> = None;
    let mut newest_draft: Option<&Value> = None;
    let (mut unread, mut flagged) = (false, false);
    // The newest member with attachments, for the page to name them.
    let mut probe: Option<Value> = None;
    for (_, message) in &ordered {
        let tags = labels(message);
        if (tags.contains(&"TRASH") && !trash) || (tags.contains(&"SPAM") && !spam) {
            continue;
        }
        let row = member(message, now)?;
        if tags.contains(&"DRAFT") {
            drafts.push(row["id"].clone());
            newest_draft = Some(message);
            continue;
        }
        unread |= row["unread"] == true;
        flagged |= row["starred"] == true;
        let email = text(&row["from"]["email"]).trim().to_lowercase();
        let name = text(&row["from"]["name"]).trim();
        if !email.is_empty() {
            match participants
                .iter_mut()
                .find(|p| text(&p["email"]).eq_ignore_ascii_case(&email))
            {
                // A bare address is named after its local part; a later
                // message that gives a real name names the participant.
                Some(known)
                    if placeholder(text(&known["name"]), &email) && !placeholder(name, &email) =>
                {
                    known["name"] = json!(name);
                }
                Some(_) => {}
                None => participants
                    .push(json!({"name": name, "email": text(&row["from"]["email"]).trim()})),
            }
        }
        if mixed(message) {
            probe = Some(row["id"].clone());
        }
        member_ids.push(row["id"].clone());
        members.push(row);
        representative = Some(message);
    }
    // A conversation of drafts alone (a search for one) is still a row, with
    // no members to act on: an empty `memberIds` targets nothing.
    // One whose every message is excluded (trashed after the listing) is no
    // row at all.
    let Some(source) = representative.or(newest_draft) else {
        return Ok(None);
    };
    let mut summary = crate::message::content::summarize(source, now)?;
    let block = json!({
        "id": id,
        "count": member_ids.len(),
        "unread": unread,
        "flagged": flagged,
        "memberIds": member_ids,
        "participants": participants,
        "complete": true,
        "members": members,
        "drafts": drafts,
    });
    summary["threadId"] = json!(id);
    summary["unread"] = json!(summary["unread"] == true || unread);
    summary["starred"] = json!(summary["starred"] == true || flagged);
    summary["thread"] = block;
    if let Some(probe) = probe {
        summary["attachmentProbe"] = probe;
    }
    Ok(Some(summary))
}

#[cfg(test)]
#[path = "gmail_threads_tests.rs"]
mod tests;
