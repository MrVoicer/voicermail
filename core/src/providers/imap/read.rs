//! Mailbox discovery, UID search and MIME reads. No protocol is interpreted by QML.
use super::*;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use std::collections::{BTreeMap, BTreeSet};
pub(crate) mod offline;
mod parts;
mod search;

/// What the reader's copy of a message says one attachment locator is: the
/// independent record a section's bytes are checked against before they are
/// served as that file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Locator {
    pub(crate) filename: String,
    pub(crate) mime: String,
    /// Decoded bytes: exact from a whole read, an upper-bound estimate from a
    /// part-by-part read.
    pub(crate) size: u64,
    /// Where the part was on the wire, when the copy's ids are the server's
    /// own section numbers (a part-by-part read, `"numbering":"sections"`).
    /// `None` when the whole-message parser numbered them.
    pub(crate) placement: Option<Placement>,
}
/// A part's place and shape on the wire, from the server's BODYSTRUCTURE.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placement {
    pub(crate) section: String,
    pub(crate) encoding: String,
    pub(crate) octets: u64,
}
impl Locator {
    /// Whether a decoded size fits this locator's: exactly for a whole read's
    /// copy, under the wire estimate (by at most 5% + 64 bytes) otherwise.
    pub(crate) fn fits(&self, size: u64) -> bool {
        if self.placement.is_none() {
            return size == self.size;
        }
        size <= self.size && self.size - size <= self.size / 20 + 64
    }
}
tokio::task_local! {
    /// The locators of the message an `imap.attachment(s)` call names, from
    /// the reader's cached copy (the session sets them; IPC cannot). Without
    /// them every attachment comes from a whole read.
    pub(crate) static LOCATORS: std::collections::HashMap<String, Locator>;
}
/// Every attachment locator of a cached message resource, by `attachmentId`.
/// An id that names two different files is left out: neither is trusted.
/// Placements are kept only from a copy whose ids are section numbers, and
/// only complete ones.
pub(crate) fn locators(resource: &Value) -> std::collections::HashMap<String, Locator> {
    fn walk(
        part: &Value,
        sections: bool,
        depth: usize,
        left: &mut usize,
        out: &mut Vec<(String, Option<Locator>)>,
    ) {
        if depth > 12 || *left == 0 {
            return;
        }
        *left -= 1;
        if let Some(children) = part["parts"].as_array() {
            for child in children {
                walk(child, sections, depth + 1, left, out);
            }
        }
        let id = part["body"]["attachmentId"].as_str().unwrap_or("");
        if id.is_empty() {
            return;
        }
        let wire = &part["body"]["wire"];
        let placement = match (
            wire["section"].as_str(),
            wire["encoding"].as_str(),
            wire["octets"].as_u64(),
        ) {
            (Some(section), Some(encoding), Some(octets)) if sections => Some(Placement {
                section: section.to_owned(),
                encoding: encoding.to_ascii_lowercase(),
                octets,
            }),
            _ => None,
        };
        // A section-numbered copy whose part lacks its placement is not
        // trusted at all: its id could be either numbering.
        let trusted = !(sections && placement.is_none());
        out.push((
            id.to_owned(),
            trusted.then(|| Locator {
                filename: part["filename"].as_str().unwrap_or("").to_owned(),
                mime: part["mimeType"].as_str().unwrap_or("").to_ascii_lowercase(),
                size: part["body"]["size"].as_u64().unwrap_or(0),
                placement,
            }),
        ));
    }
    let sections = resource["numbering"] == "sections";
    let mut all = Vec::new();
    walk(&resource["payload"], sections, 0, &mut 4096, &mut all);
    let mut out = std::collections::HashMap::new();
    let mut ambiguous = BTreeSet::new();
    for (id, locator) in all {
        let Some(locator) = locator else {
            ambiguous.insert(id);
            continue;
        };
        if out.get(&id).is_some_and(|known| *known != locator) {
            ambiguous.insert(id.clone());
        }
        out.insert(id, locator);
    }
    out.retain(|id, _| !ambiguous.contains(id));
    out
}
#[derive(Clone, Debug, PartialEq)]
enum Node {
    Text(Vec<u8>),
    List(Vec<Node>),
    End,
}
impl Node {
    fn text(&self) -> &[u8] {
        if let Self::Text(t) = self { t } else { b"" }
    }
    fn is(&self, value: &str) -> bool {
        self.text().eq_ignore_ascii_case(value.as_bytes())
    }
    fn number(&self) -> Option<u32> {
        std::str::from_utf8(self.text())
            .ok()?
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
    }
    fn list(&self) -> &[Node] {
        if let Self::List(v) = self { v } else { &[] }
    }
    fn string(&self) -> Result<String> {
        String::from_utf8(self.text().to_vec()).map_err(|_| "imap_invalid_response")
    }
}
fn nodes(data: &[u8]) -> Result<Vec<Vec<Node>>> {
    fn parse(
        data: &[u8],
        at: &mut usize,
        nested: bool,
        budget: &mut usize,
        depth: usize,
    ) -> Result<Vec<Node>> {
        if depth > 64 {
            return Err("imap_response_too_complex");
        }
        let mut out = Vec::new();
        while *at < data.len() {
            if *budget == 0 {
                return Err("imap_response_too_complex");
            }
            *budget -= 1;
            if !nested && matches!(out.last(), None | Some(Node::End)) {
                status_line(data, at, &mut out);
                if *at >= data.len() {
                    break;
                }
            }
            match data[*at] {
                b' ' | b'\t' | b'\r' => {
                    *at += 1;
                }
                b'\n' => {
                    *at += 1;
                    if !nested {
                        out.push(Node::End)
                    }
                }
                b'(' => {
                    *at += 1;
                    if nested && out.len() > 100000 {
                        return Err("imap_response_too_complex");
                    }
                    out.push(Node::List(parse(data, at, true, budget, depth + 1)?));
                }
                b')' => {
                    if !nested {
                        return Err("imap_invalid_response");
                    }
                    *at += 1;
                    return Ok(out);
                }
                b'"' => {
                    *at += 1;
                    let mut v = Vec::new();
                    let mut ended = false;
                    while *at < data.len() {
                        let c = data[*at];
                        *at += 1;
                        if c == b'"' {
                            ended = true;
                            break;
                        }
                        if c == b'\\' {
                            let c = *data.get(*at).ok_or("imap_invalid_response")?;
                            *at += 1;
                            v.push(c)
                        } else {
                            v.push(c)
                        }
                    }
                    if !ended {
                        return Err("imap_invalid_response");
                    }
                    out.push(Node::Text(v));
                }
                b'{' => {
                    let start = *at + 1;
                    let close = data[start..]
                        .iter()
                        .position(|b| *b == b'}')
                        .ok_or("imap_invalid_response")?
                        + start;
                    let n = std::str::from_utf8(&data[start..close])
                        .map_err(|_| "imap_invalid_response")?
                        .trim_end_matches('+')
                        .parse::<usize>()
                        .map_err(|_| "imap_invalid_response")?;
                    *at = close + 1;
                    if data.get(*at..*at + 2) != Some(b"\r\n") {
                        return Err("imap_invalid_response");
                    }
                    *at += 2;
                    if n > data.len() - *at {
                        return Err("imap_invalid_response");
                    }
                    out.push(Node::Text(data[*at..*at + n].to_vec()));
                    *at += n;
                }
                _ => {
                    let start = *at;
                    let mut brackets = 0usize;
                    while *at < data.len() {
                        let c = data[*at];
                        if brackets == 0 && (c.is_ascii_whitespace() || c == b'(' || c == b')') {
                            break;
                        }
                        if c == b'[' {
                            brackets += 1
                        } else if c == b']' {
                            brackets = brackets.saturating_sub(1)
                        }
                        *at += 1;
                    }
                    if *at == start {
                        return Err("imap_invalid_response");
                    }
                    out.push(Node::Text(data[start..*at].to_vec()));
                }
            }
        }
        if nested {
            return Err("imap_invalid_response");
        }
        Ok(out)
    }
    /// Status responses (RFC 3501 §7.1) and continuation requests end in
    /// free-form `text`, which may hold unpaired quotes, parentheses or braces.
    /// Emit their tag, status word and optional `[code]` as tokens and the rest
    /// of the line as one text node so it is never parsed as structure.
    fn status_line(data: &[u8], at: &mut usize, out: &mut Vec<Node>) {
        let line_end = data[*at..]
            .iter()
            .position(|b| *b == b'\n')
            .map_or(data.len(), |p| *at + p);
        let consumed = line_end - *at;
        let line = data[*at..line_end]
            .strip_suffix(b"\r")
            .unwrap_or(&data[*at..line_end]);
        let word = |from: usize| {
            let len = line[from..]
                .iter()
                .position(|b| *b == b' ')
                .unwrap_or(line.len() - from);
            from + len
        };
        let tag_end = word(0);
        let tag = &line[..tag_end];
        let mut pos;
        let mut tokens = vec![Node::Text(tag.to_vec())];
        if tag == b"+" {
            pos = tag_end;
        } else {
            if tag.is_empty() || tag_end >= line.len() {
                return;
            }
            let status_end = word(tag_end + 1);
            let status = &line[tag_end + 1..status_end];
            if !["OK", "NO", "BAD", "PREAUTH", "BYE"]
                .iter()
                .any(|s| status.eq_ignore_ascii_case(s.as_bytes()))
            {
                return;
            }
            tokens.push(Node::Text(status.to_vec()));
            pos = status_end;
            if line.get(pos..pos + 2) == Some(b" [") {
                let mut depth = 0usize;
                let close = line[pos + 1..].iter().position(|b| {
                    match b {
                        b'[' => depth += 1,
                        b']' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                });
                // An unclosed code is left in the free text.
                if let Some(close) = close {
                    tokens.push(Node::Text(line[pos + 1..pos + close + 2].to_vec()));
                    pos += close + 2;
                }
            }
        }
        let text = line[pos..].trim_ascii();
        if !text.is_empty() {
            tokens.push(Node::Text(text.to_vec()));
        }
        out.extend(tokens);
        *at += consumed;
    }
    let flat = parse(data, &mut 0, false, &mut (LIMIT * 2), 0)?;
    Ok(flat
        .split(|n| *n == Node::End)
        .filter(|row| !row.is_empty())
        .map(|row| row.to_vec())
        .collect())
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Folder {
    name: String,
    delimiter: String,
    flags: Vec<String>,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Mailboxes {
    folders: Vec<Folder>,
    pub(super) special: BTreeMap<String, String>,
    pub(super) capabilities: Vec<String>,
}
struct Cached {
    key: String,
    boxes: Mailboxes,
    since: Instant,
}
static EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(super) async fn invalidate() {
    EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    BOXES.get_or_init(Default::default).lock().await.clear();
}
static BOXES: OnceLock<tokio::sync::Mutex<Vec<Cached>>> = OnceLock::new();
fn cache_key(p: &Value) -> String {
    json!([p["settings"], p["credential"], p["oauth"]]).to_string()
}
fn parse_folders(data: &[u8]) -> Result<Mailboxes> {
    let mut folders = Vec::new();
    let mut capabilities = Vec::new();
    for line in nodes(data)? {
        if line.len() >= 3 && line[0].is("*") && line[1].is("CAPABILITY") {
            capabilities = line[2..]
                .iter()
                .map(Node::string)
                .collect::<Result<Vec<_>>>()?;
        }
        if line.len() < 5 || !line[0].is("*") || !line[1].is("LIST") {
            continue;
        }
        let flags = line[2]
            .list()
            .iter()
            .map(Node::string)
            .collect::<Result<Vec<_>>>()?;
        let name = line[4].string()?;
        quote(&name)?;
        let delimiter = if line[3].is("NIL") {
            String::new()
        } else {
            line[3].string()?
        };
        folders.push(Folder {
            name,
            delimiter,
            flags,
        });
    }
    let mut special = BTreeMap::new();
    for folder in &folders {
        if folder
            .flags
            .iter()
            .any(|f| f.eq_ignore_ascii_case("\\Noselect"))
        {
            continue;
        }
        for flag in &folder.flags {
            let flag = flag.to_ascii_lowercase();
            if [
                "\\sent",
                "\\trash",
                "\\drafts",
                "\\archive",
                "\\junk",
                "\\all",
                "\\inbox",
            ]
            .contains(&flag.as_str())
            {
                special.entry(flag).or_insert_with(|| folder.name.clone());
            }
        }
        if folder.name.eq_ignore_ascii_case("INBOX") {
            special.insert("\\inbox".into(), folder.name.clone());
        }
    }
    // Fallbacks select only an existing LIST name, never invent a destination.
    for (flag, names) in [
        ("\\sent", &["sent", "sent items", "sent messages"][..]),
        ("\\trash", &["trash", "deleted items", "deleted messages"]),
        ("\\drafts", &["drafts"]),
        ("\\archive", &["archive", "archives"]),
        ("\\junk", &["junk", "junk email", "spam"]),
    ] {
        if special.contains_key(flag) {
            continue;
        }
        let selectable = |f: &&Folder| {
            !f.flags
                .iter()
                .any(|flag| flag.eq_ignore_ascii_case("\\Noselect"))
        };
        // A top-level name wins; otherwise match the last hierarchy segment so
        // namespaced servers (`INBOX.Archive`, `INBOX/Sent`) are found too.
        let found = folders
            .iter()
            .filter(selectable)
            .find(|f| names.contains(&f.name.to_ascii_lowercase().as_str()))
            .or_else(|| {
                folders.iter().filter(selectable).find(|f| {
                    !f.delimiter.is_empty()
                        && f.name.contains(f.delimiter.as_str())
                        && f.name
                            .rsplit(f.delimiter.as_str())
                            .next()
                            .is_some_and(|leaf| names.contains(&leaf.to_ascii_lowercase().as_str()))
                })
            });
        if let Some(folder) = found {
            special.insert(flag.into(), folder.name.clone());
        }
    }
    Ok(Mailboxes {
        folders,
        special,
        capabilities,
    })
}
pub(super) async fn discover_mailboxes(w: &mut Wire) -> Result<Mailboxes> {
    let mut data = command(w, "CAPABILITY").await?;
    data.extend(command(w, "LIST \"\" \"*\"").await?);
    parse_folders(&data)
}
pub(super) async fn mailboxes(w: &mut Wire, p: &Value) -> Result<Mailboxes> {
    let key = cache_key(p);
    {
        let mut cache = BOXES.get_or_init(Default::default).lock().await;
        cache.retain(|c| c.since.elapsed() < Duration::from_secs(60));
        if let Some(c) = cache.iter().find(|c| c.key == key && p["refresh"] != true) {
            return Ok(c.boxes.clone());
        }
    }
    let epoch = EPOCH.load(std::sync::atomic::Ordering::SeqCst);
    let boxes = discover_mailboxes(w).await?;
    let mut cache = BOXES.get_or_init(Default::default).lock().await;
    if cache.len() >= 32 {
        cache.remove(0);
    }
    if epoch != EPOCH.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(boxes);
    }
    cache.push(Cached {
        key,
        boxes: boxes.clone(),
        since: Instant::now(),
    });
    Ok(boxes)
}
pub(super) fn resolve(boxes: &Mailboxes, name: &str) -> Result<String> {
    if name.starts_with('\\') {
        boxes
            .special
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or("imap_folder_unavailable")
    } else {
        quote(name)?;
        Ok(name.into())
    }
}
pub(super) fn mailbox_name(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        let Some(end) = rest.find('-') else {
            out.push('&');
            out.push_str(rest);
            return out;
        };
        let chunk = &rest[..end];
        if chunk.is_empty() {
            out.push('&')
        } else {
            let decoded = STANDARD_NO_PAD
                .decode(chunk.replace(',', "/"))
                .ok()
                .filter(|b| b.len() % 2 == 0 && !b.is_empty())
                .and_then(|b| {
                    String::from_utf16(
                        &b.as_chunks::<2>()
                            .0
                            .iter()
                            .map(|s| u16::from_be_bytes([s[0], s[1]]))
                            .collect::<Vec<_>>(),
                    )
                    .ok()
                });
            if let Some(decoded) = decoded {
                out.push_str(&decoded)
            } else {
                out.push('&');
                out.push_str(chunk);
                out.push('-')
            }
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}
fn folders_value(boxes: &Mailboxes) -> Value {
    let labels:Vec<_>=boxes.folders.iter().filter(|f|!f.flags.iter().any(|flag|flag.eq_ignore_ascii_case("\\Noselect"))).map(|f|json!({"id":f.name,"name":mailbox_name(&f.name),"rawName":f.name,"delimiter":f.delimiter,"system":boxes.special.values().any(|name|name==&f.name),"unread":0,"total":0,"threadsUnread":0})).collect();
    let folders:Vec<_>=boxes.folders.iter().map(|f|json!({"name":f.name,"delimiter":f.delimiter,"flags":f.flags,"selectable":!f.flags.iter().any(|flag|flag.eq_ignore_ascii_case("\\Noselect"))})).collect();
    json!({"labels":labels,"folders":folders,"special":boxes.special,"capabilities":boxes.capabilities})
}
fn query(query: &str) -> Result<(String, String)> {
    if !safe(query) {
        return Err("invalid_params");
    }
    let text = query.trim();
    let (folder, criteria) = if let Some(rest) = text.strip_prefix("folder:") {
        if rest.starts_with('"') {
            let mut at = 1;
            let bytes = rest.as_bytes();
            let mut folder = Vec::new();
            let mut ended = false;
            while at < bytes.len() {
                let b = bytes[at];
                at += 1;
                if b == b'"' {
                    ended = true;
                    break;
                }
                if b == b'\\' {
                    folder.push(*bytes.get(at).ok_or("invalid_params")?);
                    at += 1;
                } else {
                    folder.push(b)
                }
            }
            if !ended {
                return Err("invalid_params");
            }
            (
                String::from_utf8(folder).map_err(|_| "invalid_params")?,
                rest[at..].trim().to_owned(),
            )
        } else {
            let (folder, criteria) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            (folder.into(), criteria.trim().into())
        }
    } else {
        ("INBOX".into(), text.into())
    };
    let folder = if folder.is_empty() {
        "INBOX".into()
    } else {
        folder
    };
    quote(&folder)?;
    let criteria = criteria
        .replace("\\n", " ")
        .replace("\\r", " ")
        .replace("\\t", " ");
    if !safe(&criteria) || criteria.len() > 32768 {
        return Err("invalid_params");
    }
    Ok((folder, criteria))
}
/// Non-ASCII criteria must declare their charset (RFC 3501 §6.4.4). Without it
/// servers such as Purelymail treat a Greek or accented term as matching all mail
fn uid_search(criteria: &str) -> String {
    if criteria.is_ascii() {
        format!("UID SEARCH {criteria}")
    } else {
        format!("UID SEARCH CHARSET UTF-8 {criteria}")
    }
}
fn search_uids(data: &[u8]) -> Result<Vec<u32>> {
    let mut out = BTreeSet::new();
    for row in nodes(data)? {
        if row.len() >= 2 && row[0].is("*") && row[1].is("SEARCH") {
            for n in &row[2..] {
                if let Some(uid) = n.number() {
                    out.insert(uid);
                }
            }
        }
    }
    Ok(out.into_iter().collect())
}
fn fetched_dates(data: &[u8]) -> Result<BTreeMap<u32, i64>> {
    let mut dates = BTreeMap::new();
    for row in nodes(data)? {
        if row.len() < 4 || !row[0].is("*") || !row[2].is("FETCH") {
            continue;
        }
        let mut uid = None;
        let mut date = None;
        for pair in row[3].list().as_chunks::<2>().0 {
            if pair[0].is("UID") {
                uid = pair[1].number();
            } else if pair[0].is("INTERNALDATE") {
                date = Some(
                    chrono::DateTime::parse_from_str(
                        pair[1].string()?.trim(),
                        "%d-%b-%Y %H:%M:%S %z",
                    )
                    .map(|date| date.timestamp_millis())
                    .unwrap_or(0),
                );
            }
        }
        if let Some(uid) = uid {
            if let Some(date) = date {
                dates.insert(uid, date);
            } else {
                // Unsolicited UID/FLAGS updates must not erase an arrival date.
                dates.entry(uid).or_insert(0);
            }
        }
    }
    Ok(dates)
}
fn page(
    found: &[u32],
    dates: &BTreeMap<u32, i64>,
    folder: &str,
    validity: u32,
    offset: usize,
    limit: usize,
    more: bool,
) -> Value {
    let mut ordered: Vec<_> = found
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    ordered.sort_by_key(|uid| std::cmp::Reverse((dates.get(uid).copied().unwrap_or(0), *uid)));
    let ids: Vec<_> = ordered
        .iter()
        .skip(offset)
        .take(limit)
        .map(|uid| format_id(validity, *uid, folder))
        .collect();
    let next = offset + ids.len();
    let can_continue = next < ordered.len() || more;
    json!({"ids":ids,"threadIds":[],"nextPageToken":if can_continue{format!("{validity}.{next}")}else{String::new()},"estimate":if more{ordered.len().max(offset+limit+1)}else{ordered.len()}})
}
async fn list(w: &mut Wire, p: &Value, boxes: &Mailboxes) -> Result<Value> {
    let limit = p["limit"].as_u64().unwrap_or(25).clamp(1, 100) as usize;
    let (folder, criteria) = query(p["query"].as_str().unwrap_or(""))?;
    let folder = resolve(boxes, &folder)?;
    let validity = select(w, &folder).await?.validity;
    let offset = match p["pageToken"].as_str().unwrap_or("") {
        "" => 0,
        token => {
            let (generation, offset) = token.split_once('.').ok_or("imap_search_expired")?;
            if generation.parse::<u32>().ok() != Some(validity) {
                return Err("imap_search_expired");
            }
            offset
                .parse::<usize>()
                .ok()
                .filter(|n| *n <= 10_000_000)
                .ok_or("invalid_params")?
        }
    };
    let mut found = Vec::new();
    let mut ceiling = None;
    if let Some(token) = p["continuation"].as_str() {
        if token.len() > 128 * 1024 {
            return Err("invalid_params");
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(token)
            .map_err(|_| "invalid_params")?;
        let state: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_params")?;
        if state["folder"] != folder
            || state["criteria"] != criteria
            || state["accountId"] != p["accountId"]
            || state["requestToken"] != p["requestToken"]
        {
            return Err("invalid_params");
        }
        if state["uidValidity"].as_u64() != Some(u64::from(validity)) {
            return Err("imap_search_expired");
        }
        found = state["found"]
            .as_array()
            .ok_or("invalid_params")?
            .iter()
            .map(|n| {
                n.as_u64()
                    .filter(|n| *n > 0 && *n <= u32::MAX as u64)
                    .map(|n| n as u32)
                    .ok_or("invalid_params")
            })
            .collect::<Result<Vec<_>>>()?;
        ceiling = Some(
            state["ceiling"]
                .as_u64()
                .filter(|n| *n <= u32::MAX as u64)
                .ok_or("invalid_params")? as u32,
        );
    }
    // UID order is not arrival order (notably during Proton Bridge imports).
    // No UID window is a settled newest prefix: collect dates before paging.
    let scan = async {
        // Keep the compact, response-limited UID snapshot. Batches of snapshot
        // UIDs bound the larger date responses without walking gaps in sparse
        // UIDs or relying on sequence numbers that move when mail is expunged.
        let mut snapshot: Vec<_> = fetched_dates(&command(w, "UID FETCH 1:* (UID)").await?)?
            .into_keys()
            .collect();
        let mut dates = BTreeMap::new();
        for window in snapshot.chunks(4096) {
            // Name the batch by its first and last UID, never as a list: 1795
            // four-digit UIDs make a 9 KB argument, which Stalwart refuses with
            // `BAD [PARSE] Argument exceeds maximum length of 4096 bytes` and
            // other servers answer by closing the connection. The range adds
            // no message: the batch is a contiguous slice of the sorted
            // snapshot and new mail only ever gets a higher UID, so any other
            // UID it spans was expunged or never assigned.
            let (first, last) = (window[0], window[window.len() - 1]);
            let set = if first == last {
                first.to_string()
            } else {
                format!("{first}:{last}")
            };
            let fetched =
                fetched_dates(&command(w, &format!("UID FETCH {set} (UID INTERNALDATE)")).await?)?;
            // Ignore unsolicited updates outside this batch (including arrivals
            // after the snapshot), and drop messages expunged before this fetch.
            dates.extend(
                fetched
                    .into_iter()
                    .filter(|(uid, _)| window.binary_search(uid).is_ok()),
            );
        }
        snapshot.retain(|uid| dates.contains_key(uid));
        if let Some(ceiling) = ceiling {
            snapshot.retain(|uid| *uid <= ceiling)
        }
        if criteria.is_empty() {
            return Ok::<_, &'static str>((snapshot, dates));
        }
        let mut matches = Vec::new();
        for window in snapshot.chunks(4096).rev() {
            let first = window[0];
            let last = *window.last().unwrap();
            matches.extend(search_uids(
                &command(w, &uid_search(&format!("UID {first}:{last} {criteria}"))).await?,
            )?);
        }
        Ok((matches, dates))
    }
    .await;
    let (mut matches, dates) = scan?;
    found.append(&mut matches);
    // Ignore continuation UIDs that were expunged since their snapshot.
    found.retain(|uid| dates.contains_key(uid));
    Ok(json!({"page":page(&found,&dates,&folder,validity,offset,limit,false)}))
}
fn flags_labels(flags: &[String], folder: &str, boxes: &Mailboxes) -> Vec<String> {
    let has = |flag: &str| flags.iter().any(|f| f.eq_ignore_ascii_case(flag));
    let mut labels = Vec::new();
    if !has("\\Seen") {
        labels.push("UNREAD".into())
    }
    for (flag, label) in [
        ("\\Flagged", "STARRED"),
        ("\\Draft", "DRAFT"),
        ("\\Deleted", "TRASH"),
    ] {
        if has(flag) {
            labels.push(label.into())
        }
    }
    if folder.eq_ignore_ascii_case("INBOX") {
        labels.push("INBOX".into())
    }
    for (flag, label) in [
        ("\\sent", "SENT"),
        ("\\trash", "TRASH"),
        ("\\drafts", "DRAFT"),
        ("\\junk", "SPAM"),
    ] {
        if boxes
            .special
            .get(flag)
            .is_some_and(|name| name.eq_ignore_ascii_case(folder))
            && !labels.iter().any(|id| id == label)
        {
            labels.push(label.into())
        }
    }
    labels
}
/// How much of a message's text a list row reads for its preview. Enough for
/// a plain part after a MIME preamble, or the first words of most HTML.
const PREVIEW_BYTES: usize = 4096;
/// The list row's header fields, unchanged: the row's payload is built from
/// these alone, so a preview never changes what a row's headers say.
const ROW_FIELDS: &str = "FROM TO CC SUBJECT DATE MESSAGE-ID REPLY-TO LIST-UNSUBSCRIBE";
/// What a header-only row reads besides its headers: the MIME structure (for
/// attachments) and the head of the text with the two headers that say how to
/// read it (for the preview). Never parsed as the message itself.
fn row_items() -> String {
    format!(
        "BODYSTRUCTURE BODY.PEEK[HEADER.FIELDS ({ROW_FIELDS})] BODY.PEEK[HEADER.FIELDS (CONTENT-TYPE CONTENT-TRANSFER-ENCODING)] BODY.PEEK[TEXT]<0.{PREVIEW_BYTES}>"
    )
}
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}
/// The preview of a header-only row: its Content-Type and transfer-encoding
/// headers joined to the first `PREVIEW_BYTES` of its text. A cut body ends at
/// its last whole line, so a base64 or quoted-printable line is never split; a
/// part still cut short gives an empty preview, never an error.
fn partial_preview(head: &[u8], text: &[u8]) -> String {
    if text.is_empty() || text.eq_ignore_ascii_case(b"NIL") {
        return String::new();
    }
    let text = if text.len() >= PREVIEW_BYTES {
        text.iter()
            .rposition(|b| *b == b'\n')
            .map_or(text, |at| &text[..=at])
    } else {
        text
    };
    let head = if head.eq_ignore_ascii_case(b"NIL") {
        b"".as_slice()
    } else {
        head.trim_ascii_end()
    };
    let mut raw = head.to_vec();
    raw.extend_from_slice(if head.is_empty() {
        b"\r\n"
    } else {
        b"\r\n\r\n"
    });
    raw.extend_from_slice(text);
    crate::message::content::raw_preview(&raw)
}
/// An IMAP `nstring` as text; NIL and anything missing are empty.
fn nstring(node: Option<&Node>) -> String {
    match node {
        Some(Node::Text(t)) if !t.eq_ignore_ascii_case(b"NIL") => {
            String::from_utf8_lossy(t).into_owned()
        }
        _ => String::new(),
    }
}
/// A BODYSTRUCTURE parameter list written back as header parameters, so
/// mailparse reads them as it reads a header (RFC 2231 continuations and
/// charsets included). Names that are not tokens are dropped.
fn header_params(node: Option<&Node>) -> String {
    let mut out = String::new();
    for pair in node.map_or(&[][..], Node::list).as_chunks::<2>().0 {
        let key = nstring(Some(&pair[0]));
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'_' | b'.'))
        {
            continue;
        }
        let value: String = nstring(Some(&pair[1]))
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        out.push_str(&format!("; {key}=\"{value}\""));
    }
    out
}
/// The attachments a header-only row names, read from BODYSTRUCTURE (RFC 3501
/// §7.4.2): leaf parts with an `attachment` disposition, or a file name on a
/// part that is not text. A picture with a Content-ID that is not an
/// `attachment` is the HTML's own (shown inline) and is not counted. The walk
/// is bounded in depth and parts.
fn structure_attachments(structure: &Node) -> (u64, Vec<Value>) {
    fn walk(
        node: &Node,
        depth: usize,
        budget: &mut usize,
        count: &mut u64,
        names: &mut Vec<Value>,
    ) {
        let list = node.list();
        if list.is_empty() || depth > 12 || *budget == 0 {
            return;
        }
        *budget -= 1;
        if matches!(list[0], Node::List(_)) {
            for child in list.iter().take_while(|n| matches!(n, Node::List(_))) {
                walk(child, depth + 1, budget, count, names);
            }
            return;
        }
        let kind = nstring(list.first()).to_ascii_lowercase();
        let subtype = nstring(list.get(1)).to_ascii_lowercase();
        let mime = format!("{kind}/{subtype}");
        let ctype = mailparse::parse_content_type(&format!("{mime}{}", header_params(list.get(2))));
        let content_id = nstring(list.get(3));
        // Extension data follows the basic fields: text adds a line count,
        // message/rfc822 an envelope, a body and a line count; then MD5, then
        // the disposition.
        let md5 = match (kind.as_str(), subtype.as_str()) {
            ("text", _) => 8,
            ("message", "rfc822" | "global") => 10,
            _ => 7,
        };
        let (kind_of_disposition, disposition) = match list.get(md5 + 1) {
            Some(Node::List(d)) if !d.is_empty() => {
                let name = nstring(d.first()).to_ascii_lowercase();
                let parsed = mailparse::parse_content_disposition(&format!(
                    "{name}{}",
                    header_params(d.get(1))
                ));
                (name, Some(parsed))
            }
            _ => (String::new(), None),
        };
        let filename = disposition
            .as_ref()
            .and_then(|d| d.params.get("filename"))
            .or_else(|| ctype.params.get("name"))
            .map(|name| name.trim().to_owned())
            .unwrap_or_default();
        let attachment = if kind_of_disposition == "attachment" {
            true
        } else if kind == "image" && !content_id.is_empty() {
            false
        } else {
            kind != "text" && !filename.is_empty()
        };
        if !attachment {
            return;
        }
        *count += 1;
        if names.len() < 3 {
            names.push(json!({"filename":if filename.is_empty(){"attachment"}else{&filename},"mimeType":mime}));
        }
    }
    let (mut count, mut names) = (0, Vec::new());
    walk(structure, 0, &mut 4096, &mut count, &mut names);
    (count, names)
}
fn parse_messages(
    data: &[u8],
    folder: &str,
    validity: u32,
    full: bool,
    boxes: &Mailboxes,
) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    for row in nodes(data)? {
        if row.len() < 4 || !row[0].is("*") || !row[2].is("FETCH") {
            continue;
        }
        let fields = row[3].list();
        let mut uid = None;
        let mut flags = Vec::new();
        let mut date = 0i64;
        let mut size = 0u64;
        let mut raw = None;
        let mut mime_head = None;
        let mut text = None;
        let mut structure = None;
        let mut i = 0;
        while i + 1 < fields.len() {
            let key = &fields[i];
            let value = &fields[i + 1];
            if key.is("UID") {
                uid = value.number()
            } else if key.is("FLAGS") {
                flags = value
                    .list()
                    .iter()
                    .map(Node::string)
                    .collect::<Result<Vec<_>>>()?
            } else if key.is("INTERNALDATE") {
                date = chrono::DateTime::parse_from_str(&value.string()?, "%d-%b-%Y %H:%M:%S %z")
                    .map(|d| d.timestamp_millis())
                    .unwrap_or(0)
            } else if key.is("RFC822.SIZE") {
                size = std::str::from_utf8(value.text())
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0)
            } else if key.is("BODYSTRUCTURE") {
                structure = Some(value)
            } else if key.text().to_ascii_uppercase().starts_with(b"BODY[") {
                // A header-only row fetches three sections: the row's headers
                // (its payload), the MIME headers and the head of the text
                // (its preview only).
                let section = key.text().to_ascii_uppercase();
                if section.starts_with(b"BODY[TEXT]") {
                    text = Some(value.text())
                } else if contains(&section, b"HEADER.FIELDS")
                    && contains(&section, b"CONTENT-TYPE")
                    && !contains(&section, b"SUBJECT")
                    && !contains(&section, b"FROM")
                {
                    mime_head = Some(value.text())
                } else if !full || section.ends_with(b"]") {
                    // A full read never asks for part of the message:
                    // `BODY[]<0>` is not the message.
                    raw = Some(value.text())
                }
            }
            i += 2;
        }
        let Some(uid) = uid else { continue };
        let Some(raw) = raw else { continue };
        // The IMAP transport already bounds a whole response at `LIMIT`, so a full
        // read may carry a message with attachments larger than `MAX_MESSAGE`.
        let payload = crate::message::parse_up_to(raw, LIMIT)?;
        let id = format_id(validity, uid, folder);
        let snippet = if full {
            crate::message::content::preview(&payload)
        } else {
            text.map_or_else(String::new, |text| {
                partial_preview(mime_head.unwrap_or_default(), text)
            })
        };
        let mut message = json!({"id":id,"threadId":id,"labelIds":flags_labels(&flags,folder,boxes),"internalDate":date,"sizeEstimate":size,"snippet":snippet,"payload":payload});
        // Only a header-only row carries the hint; a full read is counted from
        // its parts by the summary itself.
        if !full && let Some(structure) = structure {
            let (count, names) = structure_attachments(structure);
            message["attachmentCount"] = json!(count);
            message["attachments"] = json!(names);
        }
        result.push(message);
    }
    Ok(result)
}
async fn messages(p: &Value) -> Result<Value> {
    let ids = p["ids"].as_array().ok_or("invalid_params")?;
    if ids.len() > 500 {
        return Err("invalid_params");
    }
    let ids = ids
        .iter()
        .map(|id| id.as_str().ok_or("invalid_params"))
        .collect::<Result<Vec<_>>>()?;
    let original_ids = ids.clone();
    let offset = if let Some(token) = p["continuation"].as_str() {
        if token.len() > 65536 {
            return Err("invalid_params");
        }
        let cursor: Value = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(token)
                .map_err(|_| "invalid_params")?,
        )
        .map_err(|_| "invalid_params")?;
        if cursor["accountId"] != p["accountId"]
            || cursor["requestToken"] != p["requestToken"]
            || cursor["ids"] != p["ids"]
        {
            return Err("invalid_params");
        }
        cursor["offset"]
            .as_u64()
            .filter(|n| *n <= ids.len() as u64)
            .ok_or("invalid_params")? as usize
    } else {
        0
    };
    let end = if p["progressive"] == true {
        (offset + 10).min(ids.len())
    } else {
        ids.len()
    };
    let ids = ids[offset..end].to_vec();
    let mut groups: BTreeMap<(String, u32), Vec<u32>> = BTreeMap::new();
    for id in &ids {
        let id = message_id(id)?;
        groups
            .entry((id.folder.to_owned(), id.validity))
            .or_default()
            .push(id.uid);
    }
    let full = p["full"] == true;
    // The reader's one message, read part by part when it is large.
    let by_parts = full && p["parts"] == true && ids.len() == 1;
    let futures = groups
        .into_iter()
        .map(|((folder, validity), uids)| async move {
            let (mut w, key) = acquire(p).await?;
            let boxes = mailboxes(&mut w, p).await?;
            select_current(&mut w, &folder, validity).await?;
            if by_parts && let [uid] = uids[..] {
                match parts::read(&mut w, uid, &folder, validity, &boxes).await {
                    Ok(Some(message)) => {
                        release(w, key).await;
                        return Ok(vec![message]);
                    }
                    // Small, unusual, or a section the server refused: whole.
                    Ok(None)
                    | Err("imap_command_failed" | "imap_part_missing" | "invalid_message") => {}
                    Err(error) => return Err(error),
                }
            }
            let set = uids
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let fetch = |items: &str| {
                format!("UID FETCH {set} (UID FLAGS INTERNALDATE RFC822.SIZE {items})")
            };
            let headers = fetch(&format!("BODY.PEEK[HEADER.FIELDS ({ROW_FIELDS})]"));
            let data = if full {
                command(&mut w, &fetch("BODY.PEEK[]")).await?
            } else {
                match command(&mut w, &fetch(&row_items())).await {
                    // A server that refuses BODYSTRUCTURE or a partial
                    // fetch still lists its mail, without previews.
                    Err("imap_command_failed") => command(&mut w, &headers).await?,
                    // A reply too large or too tangled to read (a structure
                    // line past the line bound, say) leaves this connection
                    // mid-reply: it is dropped, and a fresh one lists the
                    // headers alone.
                    Err(
                        "mail_response_too_large"
                        | "imap_response_too_complex"
                        | "imap_invalid_response",
                    ) => {
                        drop(w);
                        let data = header_rows(p, &folder, validity, &headers).await?;
                        return rows(data, folder, validity, false, boxes).await;
                    }
                    data => data?,
                }
            };
            release(w, key).await;
            if full {
                // A file served from the whole message needs all of it.
                if p["exactBody"] == true {
                    complete_bodies(&data)?;
                }
                return rows(data, folder, validity, true, boxes).await;
            }
            // Rows whose structures cannot be parsed are listed from their
            // headers instead of failing the page.
            match rows(data, folder.clone(), validity, false, boxes.clone()).await {
                Err("imap_response_too_complex" | "imap_invalid_response") => {
                    let data = header_rows(p, &folder, validity, &headers).await?;
                    rows(data, folder, validity, false, boxes).await
                }
                result => result,
            }
        });
    use futures_util::StreamExt;
    let mut results = futures_util::stream::iter(futures).buffer_unordered(4);
    let mut found = BTreeMap::new();
    let mut error = None;
    while let Some(result) = results.next().await {
        match result {
            Ok(messages) => {
                for message in messages {
                    found.insert(message["id"].as_str().unwrap_or("").to_owned(), message);
                }
            }
            Err(e) => {
                error.get_or_insert(e);
            }
        }
    }
    let mut ordered = Vec::new();
    for spelling in ids {
        let id = message_id(spelling)?;
        if let Some(mut message) = found.remove(&format_id(id.validity, id.uid, id.folder)) {
            message["id"] = json!(spelling);
            message["threadId"] = json!(spelling);
            ordered.push(message);
        }
    }
    complete_or_failed(&ordered, error)?;
    let continuation = if end < original_ids.len() && error.is_none() {
        Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&json!({"accountId":p["accountId"],"requestToken":p["requestToken"],"ids":p["ids"],"offset":end})).map_err(|_|"invalid_params")?))
    } else {
        None
    };
    Ok(json!({"messages":ordered,"warning":error,"continuation":continuation}))
}
/// Refuses (`imap_message_incomplete`) a whole-message reply any of whose
/// messages is not all there: a `BODY[]` literal must be exactly
/// RFC822.SIZE octets, or (for servers whose size is an estimate) a
/// multipart message whose closing delimiter arrived.
fn complete_bodies(data: &[u8]) -> Result<()> {
    for row in nodes(data)? {
        if row.len() < 4 || !row[0].is("*") || !row[2].is("FETCH") {
            continue;
        }
        let fields = row[3].list();
        let mut size = None;
        let mut body = None;
        for pair in fields.as_chunks::<2>().0 {
            if pair[0].is("RFC822.SIZE") {
                size = std::str::from_utf8(pair[1].text())
                    .ok()
                    .and_then(|s| s.parse::<usize>().ok());
            } else if pair[0].is("BODY[]") {
                body = Some(pair[1].text());
            }
        }
        let Some(body) = body else { continue };
        if size != Some(body.len()) && !closed_multipart(body) {
            return Err("imap_message_incomplete");
        }
    }
    Ok(())
}
/// Whether a message is multipart and its closing delimiter is there.
fn closed_multipart(raw: &[u8]) -> bool {
    let Ok((headers, _)) = mailparse::parse_headers(raw) else {
        return false;
    };
    let Some(header) = headers
        .iter()
        .find(|h| h.get_key().eq_ignore_ascii_case("Content-Type"))
    else {
        return false;
    };
    let ctype = mailparse::parse_content_type(&header.get_value());
    let Some(boundary) = ctype.params.get("boundary") else {
        return false;
    };
    ctype.mimetype.starts_with("multipart/")
        && !boundary.is_empty()
        && contains(raw, format!("\n--{boundary}--").as_bytes())
}
/// The rows of one folder's FETCH reply, parsed off the async runtime.
async fn rows(
    data: Vec<u8>,
    folder: String,
    validity: u32,
    full: bool,
    boxes: Mailboxes,
) -> Result<Vec<Value>> {
    tokio::task::spawn_blocking(move || parse_messages(&data, &folder, validity, full, &boxes))
        .await
        .map_err(|_| "worker_failed")?
}
/// The header-only listing of one folder's messages, on a connection of its
/// own (the one that failed may be mid-reply).
async fn header_rows(p: &Value, folder: &str, validity: u32, fetch: &str) -> Result<Vec<u8>> {
    let (mut w, key) = acquire(p).await?;
    mailboxes(&mut w, p).await?;
    select_current(&mut w, folder, validity).await?;
    let data = command(&mut w, fetch).await?;
    release(w, key).await;
    Ok(data)
}
/// A page where every folder fetch failed is the failure itself, not an empty
/// page: callers would otherwise read auth or network errors as missing mail.
fn complete_or_failed(ordered: &[Value], error: Option<&'static str>) -> Result<()> {
    match error {
        Some(error) if ordered.is_empty() => Err(error),
        _ => Ok(()),
    }
}
fn status(data: &[u8]) -> Result<(u64, u64)> {
    for row in nodes(data)? {
        if row.len() >= 4 && row[0].is("*") && row[1].is("STATUS") {
            let fields = row[3].list();
            let mut count = None;
            let mut unseen = None;
            for pair in fields.as_chunks::<2>().0 {
                let n = std::str::from_utf8(pair[1].text())
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok());
                if pair[0].is("MESSAGES") {
                    count = n
                } else if pair[0].is("UNSEEN") {
                    unseen = n
                }
            }
            return Ok((
                count.ok_or("imap_invalid_response")?,
                unseen.ok_or("imap_invalid_response")?,
            ));
        }
    }
    Err("imap_invalid_response")
}
pub(super) fn validate(method: &str, p: &Value) -> Result<()> {
    match method {
        "imap.list" | "imap.listContinue" => {
            query(p["query"].as_str().unwrap_or(""))?;
        }
        "imap.count" => {
            quote(string(p, "labelId")?)?;
        }
        "imap.messages" => {
            let ids = p["ids"].as_array().ok_or("invalid_params")?;
            if ids.len() > 500 {
                return Err("invalid_params");
            }
            for id in ids {
                message_id(id.as_str().ok_or("invalid_params")?)?;
            }
        }
        "imap.attachment" => {
            message_id(string(p, "messageId")?)?;
            string(p, "attachmentId")?;
        }
        "imap.attachments" => {
            message_id(string(p, "messageId")?)?;
            let ids = p["attachmentIds"].as_array().ok_or("invalid_params")?;
            let distinct: BTreeSet<_> = ids.iter().filter_map(Value::as_str).collect();
            // Each file once: a repeated id would only repeat its bytes.
            if ids.is_empty() || ids.len() > 64 || distinct.len() != ids.len() {
                return Err("invalid_params");
            }
        }
        _ => {}
    }
    Ok(())
}
pub(super) async fn call(method: &str, p: &Value) -> Result<Value> {
    if matches!(method, "imap.list" | "imap.listContinue")
        && p["query"].as_str().unwrap_or("").starts_with("search:")
    {
        return search::call(p).await;
    }
    if method == "imap.attachments" {
        return attachments(p).await;
    }
    if method == "imap.attachment" {
        let wanted = string(p, "attachmentId")?;
        let mut found = serve(p, string(p, "messageId")?, &[wanted], parts::MAX_SINGLE).await?;
        let data = found.remove(wanted).ok_or("imap_attachment_missing")?;
        return Ok(json!({ "data": data }));
    }
    if method == "imap.messages" {
        return messages(p).await;
    }
    // Refuse malformed query/folder input before any credential-bearing socket.
    if matches!(method, "imap.list" | "imap.listContinue") {
        query(p["query"].as_str().unwrap_or(""))?;
    }
    if method == "imap.count" {
        quote(string(p, "labelId")?)?;
    }
    let (mut w, key) = acquire(p).await?;
    let boxes = mailboxes(&mut w, p).await?;
    let result = match method {
        "imap.folders" => folders_value(&boxes),
        "imap.list" | "imap.listContinue" => list(&mut w, p, &boxes).await?,
        "imap.count" => {
            let id = string(p, "labelId")?;
            let folder = resolve(&boxes, id)?;
            let data = command(
                &mut w,
                &format!("STATUS {} (MESSAGES UNSEEN)", quote(&folder)?),
            )
            .await?;
            let (total, unread) = status(&data)?;
            json!({"id":id,"unread":unread,"total":total,"threadsUnread":unread})
        }
        _ => return Err("method_not_found"),
    };
    if result["warning"]
        .as_str()
        .is_some_and(|warning| !warning.is_empty())
    {
        return Ok(result);
    }
    release(w, key).await;
    Ok(result)
}
/// The headers' one Content-Transfer-Encoding (lowercase; `7bit` when there
/// is none), or `None` when they name two different ones: the checks would
/// read one while the decoder used the other.
pub(super) fn single_encoding(headers: &[Value]) -> Option<String> {
    let mut found: Option<String> = None;
    for header in headers {
        if !header["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case("Content-Transfer-Encoding"))
        {
            continue;
        }
        let value = header["value"].as_str()?.trim().to_ascii_lowercase();
        match &found {
            Some(known) if *known != value => return None,
            _ => found = Some(value),
        }
    }
    Some(found.unwrap_or_else(|| "7bit".into()))
}
/// The decoded bytes (base64url) of one file of a whole read. With the
/// reader's locator the part must be that file: by its id and exact name,
/// type and size when the copy was numbered by the whole-message parser
/// (as this read is); by name, type and size alone when it was numbered by
/// sections, and then only if exactly one part fits. Without a locator, the
/// id alone (nothing else is known). A part with two transfer encodings is
/// never served.
fn whole_part<'a>(payload: &'a Value, id: &str, locator: Option<&Locator>) -> Option<&'a str> {
    fn leaves<'a>(part: &'a Value, depth: usize, left: &mut usize, out: &mut Vec<&'a Value>) {
        if depth > 12 || *left == 0 {
            return;
        }
        *left -= 1;
        match part["parts"].as_array() {
            Some(children) if !children.is_empty() => {
                for child in children {
                    leaves(child, depth + 1, left, out);
                }
            }
            _ => out.push(part),
        }
    }
    let mut all = Vec::new();
    leaves(payload, 0, &mut 4096, &mut all);
    let named = |part: &Value| {
        let Some(locator) = locator else {
            return true;
        };
        part["filename"].as_str() == Some(locator.filename.as_str())
            && part["mimeType"]
                .as_str()
                .is_some_and(|m| m.eq_ignore_ascii_case(&locator.mime))
            && part["body"]["size"]
                .as_u64()
                .is_some_and(|size| locator.fits(size))
    };
    let usable = |part: &&Value| {
        part["body"]["data"].is_string()
            && part["headers"]
                .as_array()
                .is_some_and(|h| single_encoding(h).is_some())
            && named(part)
    };
    let candidates: Vec<&Value> = if locator.is_some_and(|l| l.placement.is_some()) {
        all.into_iter().filter(usable).collect()
    } else {
        all.into_iter()
            .filter(|part| part["body"]["attachmentId"] == id)
            .filter(usable)
            .collect()
    };
    match candidates[..] {
        [part] => part["body"]["data"].as_str(),
        _ => None,
    }
}
/// The files `ids` of one message: by their own sections where the reader's
/// copy allows (`attachments_by_section`), the rest from one whole read
/// checked by `whole_part`. The answer is bounded before any byte is copied
/// into it.
async fn serve(
    p: &Value,
    message: &str,
    ids: &[&str],
    budget: u64,
) -> Result<BTreeMap<String, String>> {
    let locators = LOCATORS.try_with(Clone::clone).unwrap_or_default();
    let mut found = attachments_by_section(p, message, ids, &locators, budget).await?;
    let mut total = found.values().try_fold(0usize, |sum, data| {
        sum.checked_add(data.len())
            .filter(|sum| *sum <= MAX_ATTACHMENTS_ANSWER)
            .ok_or("imap_attachments_too_large")
    })?;
    if ids.iter().all(|id| found.contains_key(*id)) {
        return Ok(found);
    }
    let mut request = p.clone();
    request["ids"] = json!([message]);
    request["full"] = json!(true);
    request["progressive"] = json!(false);
    request["exactBody"] = json!(true);
    let data = messages(&request).await?;
    let resource = data["messages"]
        .as_array()
        .and_then(|v| v.first())
        .ok_or("imap_message_missing")?;
    let mut picked = Vec::new();
    for id in ids {
        if found.contains_key(*id) {
            continue;
        }
        let data = whole_part(&resource["payload"], id, locators.get(*id))
            .ok_or("imap_attachment_missing")?;
        total = total
            .checked_add(data.len())
            .filter(|total| *total <= MAX_ATTACHMENTS_ANSWER)
            .ok_or("imap_attachments_too_large")?;
        picked.push((*id, data));
    }
    for (id, data) in picked {
        found.insert(id.to_owned(), data.to_owned());
    }
    Ok(found)
}
/// Attachments of one message fetched by their sections alone, never the whole
/// message. Only ids a part-by-part read numbered (`Locator::placement`) are
/// fetched so; a refused fetch, or a section that is not the file its locator
/// names, is left out for the caller to read whole.
async fn attachments_by_section(
    p: &Value,
    message: &str,
    ids: &[&str],
    locators: &std::collections::HashMap<String, Locator>,
    budget: u64,
) -> Result<BTreeMap<String, String>> {
    let id = message_id(message)?;
    if !ids.iter().any(|a| {
        parts::attachment_section(a).is_some()
            && locators.get(*a).is_some_and(|l| l.placement.is_some())
    }) {
        return Ok(BTreeMap::new());
    }
    let (mut w, key) = acquire(p).await?;
    mailboxes(&mut w, p).await?;
    select_current(&mut w, id.folder, id.validity).await?;
    match parts::attachments(&mut w, id.uid, ids, locators, budget).await {
        Ok(found) => {
            release(w, key).await;
            Ok(found.into_iter().collect())
        }
        // A refusal is a completed command: the connection is in step.
        Err("imap_command_failed") => {
            release(w, key).await;
            Ok(BTreeMap::new())
        }
        // A reply that could not be read may have been left mid-way: the
        // connection is dropped, and the message is read whole.
        Err("imap_invalid_response" | "imap_response_too_complex") => Ok(BTreeMap::new()),
        Err(error) => Err(error),
    }
}
/// The most base64url text one attachments answer carries.
const MAX_ATTACHMENTS_ANSWER: usize = 32 * 1024 * 1024;
/// `imap.attachments`: several attachments of one message (Download all),
/// each fetched once by its section; any the sections cannot serve come from
/// one whole read. Ids are distinct. The sections fetched together are
/// bounded (`parts::MAX_REQUEST`, or `MAX_SINGLE` for one file) and so is the
/// answer; past either the request is refused (`imap_attachments_too_large`)
/// so the caller asks for fewer at a time.
async fn attachments(p: &Value) -> Result<Value> {
    let message = string(p, "messageId")?;
    let ids = p["attachmentIds"]
        .as_array()
        .filter(|ids| !ids.is_empty() && ids.len() <= 64)
        .ok_or("invalid_params")?
        .iter()
        .map(|id| {
            id.as_str()
                .filter(|id| !id.is_empty() && id.len() <= 256)
                .ok_or("invalid_params")
        })
        .collect::<Result<Vec<_>>>()?;
    if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err("invalid_params");
    }
    let budget = if ids.len() == 1 {
        parts::MAX_SINGLE
    } else {
        parts::MAX_REQUEST
    };
    let mut found = serve(p, message, &ids, budget).await?;
    let list = ids
        .iter()
        .map(|id| {
            let data = found.remove(*id).ok_or("imap_attachment_missing")?;
            Ok(json!({"attachmentId":id,"data":data}))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({ "attachments": list }))
}
#[cfg(test)]
mod tests;
