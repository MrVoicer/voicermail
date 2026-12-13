//! Reading a large message part by part: its BODYSTRUCTURE first, then only
//! what the reader shows (the text parts, and the pictures its HTML names by
//! `cid:`), never the attachments' bytes. The resource has the payload shape a
//! whole read has, with attachments as locators (`part:{section}`), the shape
//! a Gmail read already has. Anything this cannot read faithfully falls back
//! to the whole message.
use super::*;
use std::collections::HashMap;

/// Messages up to this size are read whole: one round trip, and the cached
/// resource keeps every attachment's bytes for thumbnails.
pub(super) const WHOLE_UP_TO: u64 = 1024 * 1024;
/// More parts than this, and the message is read whole (one FETCH names every
/// part's MIME header; servers cap a command's length).
const MAX_PARTS: usize = 100;
/// The largest picture fetched for the HTML to show inline, and all of them
/// together, in bytes on the wire.
const MAX_INLINE_PART: u64 = 4 * 1024 * 1024;
const MAX_INLINE_TOTAL: u64 = 12 * 1024 * 1024;

/// One node of a BODYSTRUCTURE, numbered as IMAP sections (RFC 3501 §6.4.5).
/// A message/rfc822 part is a leaf, as the whole-message parser leaves it.
#[derive(Debug, PartialEq)]
pub(super) struct Part {
    pub(super) section: String,
    pub(super) mime: String,
    pub(super) size: u64,
    pub(super) encoding: String,
    pub(super) disposition: String,
    pub(super) filename: bool,
    pub(super) children: Vec<Part>,
}

/// The tree of a BODYSTRUCTURE, or `None` when it is not one this reader can
/// map onto the whole-message parser's parts.
pub(super) fn structure(node: &Node) -> Option<Part> {
    fn build(node: &Node, section: String, depth: usize, count: &mut usize) -> Option<Part> {
        let list = node.list();
        *count += 1;
        if list.is_empty() || depth > 12 || *count > MAX_PARTS {
            return None;
        }
        if matches!(list[0], Node::List(_)) {
            let mut children = Vec::new();
            for (index, child) in list
                .iter()
                .take_while(|n| matches!(n, Node::List(_)))
                .enumerate()
            {
                let at = if section.is_empty() {
                    (index + 1).to_string()
                } else {
                    format!("{section}.{}", index + 1)
                };
                children.push(build(child, at, depth + 1, count)?);
            }
            let subtype = nstring(list.get(children.len())).to_ascii_lowercase();
            if subtype.is_empty() {
                return None;
            }
            return Some(Part {
                section,
                mime: format!("multipart/{subtype}"),
                size: 0,
                encoding: String::new(),
                disposition: String::new(),
                filename: false,
                children,
            });
        }
        let kind = nstring(list.first()).to_ascii_lowercase();
        let subtype = nstring(list.get(1)).to_ascii_lowercase();
        if kind.is_empty() || subtype.is_empty() {
            return None;
        }
        let size = std::str::from_utf8(list.get(6)?.text())
            .ok()?
            .parse::<u64>()
            .ok()?;
        let md5 = match (kind.as_str(), subtype.as_str()) {
            ("text", _) => 8,
            ("message", "rfc822" | "global") => 10,
            _ => 7,
        };
        let (disposition, disposition_named) = match list.get(md5 + 1) {
            Some(Node::List(d)) if !d.is_empty() => {
                let parsed =
                    mailparse::parse_content_disposition(&format!("x{}", header_params(d.get(1))));
                (
                    nstring(d.first()).to_ascii_lowercase(),
                    parsed.params.contains_key("filename"),
                )
            }
            _ => (String::new(), false),
        };
        let ctype = mailparse::parse_content_type(&format!(
            "{kind}/{subtype}{}",
            header_params(list.get(2))
        ));
        Some(Part {
            section,
            mime: format!("{kind}/{subtype}"),
            size,
            encoding: nstring(list.get(5)).to_ascii_lowercase(),
            disposition,
            filename: disposition_named || ctype.params.contains_key("name"),
            children: Vec::new(),
        })
    }
    let root = build(node, String::new(), 0, &mut 0)?;
    // A single-part message is its own body: nothing to leave out.
    if root.children.is_empty() {
        return None;
    }
    Some(root)
}

impl Part {
    fn walk<'a>(&'a self, out: &mut Vec<&'a Part>) {
        out.push(self);
        for child in &self.children {
            child.walk(out);
        }
    }
    fn leaves(&self) -> Vec<&Part> {
        let mut all = Vec::new();
        self.walk(&mut all);
        all.into_iter().filter(|p| p.children.is_empty()).collect()
    }
    /// What only the whole message can show faithfully: calendar invitations
    /// (read from their own part), and signed or encrypted mail.
    pub(super) fn needs_whole(&self) -> bool {
        let mut all = Vec::new();
        self.walk(&mut all);
        all.iter().any(|p| {
            matches!(
                p.mime.as_str(),
                "text/calendar"
                    | "application/ics"
                    | "multipart/signed"
                    | "multipart/encrypted"
                    | "application/pkcs7-mime"
                    | "application/x-pkcs7-mime"
                    | "application/pkcs7-signature"
                    | "application/x-pkcs7-signature"
                    | "application/pgp-encrypted"
                    | "application/pgp-signature"
            )
        })
    }
    /// The body text the reader shows: text parts that are not files.
    fn is_body_text(&self) -> bool {
        matches!(self.mime.as_str(), "text/plain" | "text/html")
            && self.disposition != "attachment"
            && !self.filename
    }
    /// The bytes a part decodes to, estimated from its size on the wire.
    fn decoded_size(&self) -> u64 {
        if self.encoding == "base64" {
            self.size / 4 * 3
        } else {
            self.size
        }
    }
}

/// The sections a FETCH row returned (`HEADER`, `1.MIME`, `2.1`, ...), with the
/// row's other fields. NIL sections are left out.
#[derive(Default)]
pub(super) struct Fetched {
    pub(super) sections: HashMap<String, Vec<u8>>,
    pub(super) flags: Vec<String>,
    pub(super) date: i64,
    pub(super) size: u64,
    pub(super) structure: Option<Part>,
    pub(super) structure_seen: bool,
}
pub(super) fn fetched(data: &[u8], uid: u32) -> Result<Fetched> {
    let mut out = Fetched::default();
    for row in nodes(data)? {
        if row.len() < 4 || !row[0].is("*") || !row[2].is("FETCH") {
            continue;
        }
        let fields = row[3].list();
        if !fields
            .as_chunks::<2>()
            .0
            .iter()
            .any(|pair| pair[0].is("UID") && pair[1].number() == Some(uid))
        {
            continue;
        }
        for pair in fields.as_chunks::<2>().0 {
            let (key, value) = (&pair[0], &pair[1]);
            let upper = key.text().to_ascii_uppercase();
            if key.is("FLAGS") {
                out.flags = value
                    .list()
                    .iter()
                    .map(Node::string)
                    .collect::<Result<Vec<_>>>()?;
            } else if key.is("INTERNALDATE") {
                out.date =
                    chrono::DateTime::parse_from_str(&value.string()?, "%d-%b-%Y %H:%M:%S %z")
                        .map(|d| d.timestamp_millis())
                        .unwrap_or(0);
            } else if key.is("RFC822.SIZE") {
                out.size = std::str::from_utf8(value.text())
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            } else if key.is("BODYSTRUCTURE") {
                out.structure_seen = true;
                out.structure = structure(value);
            } else if let Some(rest) = upper.strip_prefix(b"BODY[")
                && let Some(end) = rest.iter().position(|b| *b == b']')
                && !matches!(value, Node::List(_))
                && !value.text().eq_ignore_ascii_case(b"NIL")
            {
                let section = String::from_utf8_lossy(&rest[..end]).into_owned();
                out.sections.insert(section, value.text().to_vec());
            }
        }
    }
    Ok(out)
}

/// A part's own MIME header followed by its body, as one entity.
fn entity(head: &[u8], body: &[u8]) -> Vec<u8> {
    let head = head.trim_ascii_end();
    let mut raw = head.to_vec();
    raw.extend_from_slice(if head.is_empty() {
        b"\r\n"
    } else {
        b"\r\n\r\n"
    });
    raw.extend_from_slice(body);
    raw
}

/// The payload a whole read would give, from the sections fetched so far. A
/// leaf whose body was not fetched is a locator: its `attachmentId` (when it
/// is a file) and its size, no bytes.
pub(super) fn payload(root: &Part, sections: &HashMap<String, Vec<u8>>) -> Result<Value> {
    fn node(part: &Part, sections: &HashMap<String, Vec<u8>>, root: bool) -> Result<Value> {
        let head = sections
            .get(&if root {
                "HEADER".to_owned()
            } else {
                format!("{}.MIME", part.section)
            })
            .ok_or("imap_part_missing")?;
        if !part.children.is_empty() {
            let parts = part
                .children
                .iter()
                .map(|child| node(child, sections, false))
                .collect::<Result<Vec<_>>>()?;
            return Ok(
                json!({"partId":part.section,"mimeType":part.mime,"filename":"","headers":crate::message::parse_headers(head)?,"body":{"size":0},"parts":parts}),
            );
        }
        let body = sections.get(&part.section);
        let mut value = crate::message::parse_part(
            &entity(head, body.map_or(&[][..], Vec::as_slice)),
            &part.section,
            LIMIT,
        )?;
        if body.is_none() {
            value["body"]["size"] = json!(part.decoded_size());
            if let Some(body) = value["body"].as_object_mut() {
                body.remove("data");
            }
        }
        Ok(value)
    }
    node(root, sections, true)
}

/// The FETCH items naming each section once.
fn items(sections: &[String]) -> String {
    sections
        .iter()
        .map(|s| format!("BODY.PEEK[{s}]"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The reader's resource for one message read part by part, or `None` when the
/// message is small, unusual or refused and should be read whole.
pub(super) async fn read(
    w: &mut Wire,
    uid: u32,
    folder: &str,
    validity: u32,
    boxes: &Mailboxes,
) -> Result<Option<Value>> {
    let first = fetched(
        &command(
            w,
            &format!("UID FETCH {uid} (UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE)"),
        )
        .await?,
        uid,
    )?;
    let Some(root) = first.structure.as_ref() else {
        return Ok(None);
    };
    if first.size <= WHOLE_UP_TO || root.needs_whole() {
        return Ok(None);
    }
    let mut all = Vec::new();
    root.walk(&mut all);
    let mut wanted = vec!["HEADER".to_owned()];
    wanted.extend(all.iter().skip(1).map(|p| format!("{}.MIME", p.section)));
    wanted.extend(
        root.leaves()
            .into_iter()
            .filter(|p| p.is_body_text())
            .map(|p| p.section.clone()),
    );
    let second = fetched(
        &command(w, &format!("UID FETCH {uid} (UID {})", items(&wanted))).await?,
        uid,
    )?;
    // A section the server did not return (a text part above all) is never
    // read as empty: the message is read whole instead.
    if wanted
        .iter()
        .any(|section| !second.sections.contains_key(section))
    {
        return Ok(None);
    }
    let mut sections = second.sections;
    let mut built = payload(root, &sections)?;
    // The pictures the HTML shows, fetched once it is known which they are.
    let named = crate::message::content::referenced_content_ids(&json!({"payload":built}));
    if !named.is_empty() {
        let mut total = 0;
        let mut pictures = Vec::new();
        for part in root.leaves() {
            if !part.mime.starts_with("image/")
                || part.disposition == "attachment"
                || part.size > MAX_INLINE_PART
                || total + part.size > MAX_INLINE_TOTAL
            {
                continue;
            }
            let Some(head) = sections.get(&format!("{}.MIME", part.section)) else {
                continue;
            };
            let id = crate::message::parse_headers(head)?
                .iter()
                .find(|h| {
                    h["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case("Content-ID"))
                })
                .map(|h| crate::message::content::content_id(h["value"].as_str().unwrap_or("")))
                .unwrap_or_default();
            if !id.is_empty() && named.contains(&id) {
                total += part.size;
                pictures.push(part.section.clone());
            }
        }
        if !pictures.is_empty() {
            let third = fetched(
                &command(w, &format!("UID FETCH {uid} (UID {})", items(&pictures))).await?,
                uid,
            )?;
            sections.extend(third.sections);
            built = payload(root, &sections)?;
        }
    }
    let id = format_id(validity, uid, folder);
    Ok(Some(json!({
        "id":id,"threadId":id,"labelIds":flags_labels(&first.flags,folder,boxes),
        "internalDate":first.date,"sizeEstimate":first.size,
        "snippet":crate::message::content::preview(&built),"payload":built,
    })))
}

/// The IMAP section an attachment locator names: `part:2.1` is section `2.1`.
/// The whole-message parser numbers parts as IMAP does, except the body of a
/// single-part message (`part:`), which has no section of its own here.
pub(super) fn attachment_section(id: &str) -> Option<&str> {
    let section = id.strip_prefix("part:")?;
    (!section.is_empty()
        && section.len() <= 64
        && section.split('.').all(|n| {
            !n.is_empty()
                && n.len() <= 4
                && n.bytes().all(|b| b.is_ascii_digit())
                && !n.starts_with('0')
        }))
    .then_some(section)
}

/// The most bytes on the wire one attachment FETCH asks for, well under the
/// transport's response bound (`LIMIT`): MIME headers and literals add some.
const MAX_BATCH: u64 = 24 * 1024 * 1024;

/// Sections grouped so each group's parts together stay under `MAX_BATCH`. A
/// part of unknown size, or one larger than a batch, goes alone.
pub(super) fn batches<'a>(sections: &[&'a str], sizes: &HashMap<String, u64>) -> Vec<Vec<&'a str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    let mut used = MAX_BATCH;
    for section in sections {
        let size = sizes.get(*section).copied().unwrap_or(MAX_BATCH);
        if used + size > MAX_BATCH || out.is_empty() {
            out.push(Vec::new());
            used = 0;
        }
        used += size;
        out.last_mut().unwrap().push(section);
    }
    out
}

/// Attachments of one message, each fetched once by its own section: the
/// message's BODYSTRUCTURE first (for the parts' sizes), then the sections in
/// batches under the response bound. Each is decoded as a whole read would
/// decode it, or left out when the server's section is not the file the
/// locator named (the caller then reads the message whole).
pub(super) async fn attachments(
    w: &mut Wire,
    uid: u32,
    ids: &[&str],
) -> Result<HashMap<String, String>> {
    let mut sections: Vec<&str> = Vec::new();
    for section in ids.iter().filter_map(|id| attachment_section(id)) {
        if !sections.contains(&section) {
            sections.push(section);
        }
    }
    let mut out = HashMap::new();
    if sections.is_empty() {
        return Ok(out);
    }
    let shape = fetched(
        &command(w, &format!("UID FETCH {uid} (UID BODYSTRUCTURE)")).await?,
        uid,
    )?;
    let mut sizes = HashMap::new();
    if let Some(root) = &shape.structure {
        for leaf in root.leaves() {
            sizes.insert(leaf.section.clone(), leaf.size);
        }
    }
    let mut found = HashMap::new();
    for batch in batches(&sections, &sizes) {
        let mut wanted = Vec::new();
        for section in batch {
            wanted.push(format!("{section}.MIME"));
            wanted.push(section.to_owned());
        }
        found.extend(
            fetched(
                &command(w, &format!("UID FETCH {uid} (UID {})", items(&wanted))).await?,
                uid,
            )?
            .sections,
        );
    }
    for id in ids {
        let Some(section) = attachment_section(id) else {
            continue;
        };
        let (Some(head), Some(body)) = (found.get(&format!("{section}.MIME")), found.get(section))
        else {
            continue;
        };
        let Ok(part) = crate::message::parse_part(&entity(head, body), section, LIMIT) else {
            continue;
        };
        if part["body"]["attachmentId"] == *id
            && let Some(data) = part["body"]["data"].as_str()
        {
            out.insert((*id).to_owned(), data.to_owned());
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(super) fn sections_of(part: &Part) -> Vec<(String, String)> {
    let mut all = Vec::new();
    part.walk(&mut all);
    all.iter()
        .map(|p| (p.section.clone(), p.mime.clone()))
        .collect()
}
