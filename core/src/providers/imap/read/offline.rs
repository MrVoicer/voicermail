//! The IMAP conversation "Keep mail on this computer" holds: one connection
//! that lists every folder, inventories each one in bounded UID windows and
//! downloads messages, newest first. The coordinator in `sync::offline` owns
//! what is stored; this module only speaks the protocol.
use super::*;

/// A selectable folder as LIST and SPECIAL-USE describe it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Folder {
    pub(crate) name: String,
    pub(crate) display: String,
    pub(crate) delimiter: String,
    /// Lowercase special-use roles (`\inbox`, `\sent`, ...).
    pub(crate) roles: Vec<String>,
}

/// One message as an inventory window reports it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Seen {
    pub(crate) id: String,
    pub(crate) uid: u32,
    pub(crate) date: i64,
    pub(crate) size: u64,
    pub(crate) labels: Vec<String>,
}

/// A selected folder's generation and next UID.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Opened {
    pub(crate) validity: u32,
    pub(crate) uid_next: Option<u32>,
}

/// UIDs per inventory window. A window is named by its first and last UID, so
/// the argument stays far below the 4 096 bytes some servers allow.
pub(crate) const WINDOW: usize = 4096;
/// Whether a message is read part by part rather than whole.
pub(crate) const LARGE: u64 = parts::WHOLE_UP_TO;

/// Errors after which the connection may be mid-reply and must not be reused.
fn breaks(error: &str) -> bool {
    error != "imap_command_failed" && error != "imap_message_expired"
}

pub(crate) struct Session {
    wire: Option<Wire>,
    key: String,
    boxes: Mailboxes,
}

impl Session {
    /// Signs in (or reuses an idle pooled connection) and lists every folder
    /// afresh: the listing decides which mailboxes still exist.
    pub(crate) async fn open(p: &Value) -> Result<Self> {
        credentials(p)?;
        let (mut wire, key) = acquire(p).await?;
        let boxes = discover_mailboxes(&mut wire).await?;
        Ok(Self {
            wire: Some(wire),
            key,
            boxes,
        })
    }

    /// Whether the connection can carry another command.
    pub(crate) fn usable(&self) -> bool {
        self.wire.is_some()
    }

    /// Returns a healthy connection to the pool for interactive reads.
    pub(crate) async fn finish(mut self) {
        if let Some(wire) = self.wire.take() {
            release(wire, std::mem::take(&mut self.key)).await;
        }
    }

    async fn command(&mut self, cmd: &str) -> Result<Vec<u8>> {
        let wire = self.wire.as_mut().ok_or("mail_network_failed")?;
        let result = command(wire, cmd).await;
        if let Err(error) = result
            && breaks(error)
        {
            self.wire = None;
        }
        result
    }

    /// Every selectable folder, INBOX first, in listing order otherwise.
    pub(crate) fn folders(&self) -> Vec<Folder> {
        let mut out: Vec<Folder> = self
            .boxes
            .folders
            .iter()
            .filter(|f| {
                !f.flags
                    .iter()
                    .any(|flag| flag.eq_ignore_ascii_case("\\Noselect"))
            })
            .map(|f| {
                let mut roles: Vec<String> = self
                    .boxes
                    .special
                    .iter()
                    .filter(|(_, name)| **name == f.name)
                    .map(|(role, _)| role.clone())
                    .collect();
                for flag in &f.flags {
                    let flag = flag.to_ascii_lowercase();
                    if flag == "\\flagged" && !roles.contains(&flag) {
                        roles.push(flag);
                    }
                }
                roles.sort();
                Folder {
                    name: f.name.clone(),
                    display: mailbox_name(&f.name),
                    delimiter: f.delimiter.clone(),
                    roles,
                }
            })
            .collect();
        out.sort_by_key(|f| !f.name.eq_ignore_ascii_case("INBOX"));
        out
    }

    /// Selects a folder.
    pub(crate) async fn open_folder(&mut self, folder: &str) -> Result<Opened> {
        let wire = self.wire.as_mut().ok_or("mail_network_failed")?;
        match select(wire, folder).await {
            Ok(selection) => Ok(Opened {
                validity: selection.validity,
                uid_next: selection.uid_next,
            }),
            Err(error) => {
                if breaks(error) {
                    self.wire = None;
                }
                Err(error)
            }
        }
    }

    /// The selected folder's UIDs, ascending.
    pub(crate) async fn uids(&mut self) -> Result<Vec<u32>> {
        let data = self.command("UID FETCH 1:* (UID)").await?;
        Ok(fetched_dates(&data)?.into_keys().collect())
    }

    /// One inventory window of the selected folder: each message of `window`
    /// still there, with its arrival date, size and flags. Unsolicited
    /// updates outside the window are ignored.
    pub(crate) async fn window(
        &mut self,
        folder: &str,
        validity: u32,
        window: &[u32],
    ) -> Result<Vec<Seen>> {
        let (Some(first), Some(last)) = (window.first(), window.last()) else {
            return Ok(Vec::new());
        };
        let set = if first == last {
            first.to_string()
        } else {
            format!("{first}:{last}")
        };
        let data = self
            .command(&format!(
                "UID FETCH {set} (UID FLAGS INTERNALDATE RFC822.SIZE)"
            ))
            .await?;
        let mut out = BTreeMap::new();
        for row in nodes(&data)? {
            if row.len() < 4 || !row[0].is("*") || !row[2].is("FETCH") {
                continue;
            }
            let mut uid = None;
            let mut date = None;
            let mut size = 0u64;
            let mut flags = None;
            for pair in row[3].list().as_chunks::<2>().0 {
                if pair[0].is("UID") {
                    uid = pair[1].number();
                } else if pair[0].is("INTERNALDATE") {
                    date = Some(
                        chrono::DateTime::parse_from_str(
                            pair[1].string()?.trim(),
                            "%d-%b-%Y %H:%M:%S %z",
                        )
                        .map(|d| d.timestamp_millis())
                        .unwrap_or(0),
                    );
                } else if pair[0].is("RFC822.SIZE") {
                    size = std::str::from_utf8(pair[1].text())
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                } else if pair[0].is("FLAGS") {
                    flags = Some(
                        pair[1]
                            .list()
                            .iter()
                            .map(Node::string)
                            .collect::<Result<Vec<_>>>()?,
                    );
                }
            }
            let (Some(uid), Some(date), Some(flags)) = (uid, date, flags) else {
                continue;
            };
            if window.binary_search(&uid).is_err() {
                continue;
            }
            out.insert(
                uid,
                Seen {
                    id: format_id(validity, uid, folder),
                    uid,
                    date,
                    size,
                    labels: flags_labels(&flags, folder, &self.boxes),
                },
            );
        }
        Ok(out.into_values().collect())
    }

    /// Downloads messages of one folder for keeping: a large one part by part
    /// (text and the pictures its HTML shows; attachments as locators), the
    /// rest whole in one request, each checked to be complete. The folder is
    /// selected again on this connection and must still have `validity`.
    /// Messages the server no longer has are simply absent from the answer.
    pub(crate) async fn fetch(
        &mut self,
        folder: &str,
        validity: u32,
        uids: &[u32],
        large: bool,
    ) -> Result<Vec<Value>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let wire = self.wire.as_mut().ok_or("mail_network_failed")?;
        if let Err(error) = select_current(wire, folder, validity).await {
            if breaks(error) {
                self.wire = None;
            }
            return Err(error);
        }
        if large && let [uid] = uids {
            let wire = self.wire.as_mut().ok_or("mail_network_failed")?;
            match parts::read(wire, *uid, folder, validity, &self.boxes).await {
                Ok(Some(message)) => return Ok(vec![message]),
                // Small, unusual, or a section the server refused: whole.
                Ok(None) | Err("imap_command_failed" | "imap_part_missing" | "invalid_message") => {
                }
                Err(error) => {
                    self.wire = None;
                    return Err(error);
                }
            }
        }
        let set = uids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let data = self
            .command(&format!(
                "UID FETCH {set} (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])"
            ))
            .await?;
        complete_bodies(&data)?;
        let messages = rows(data, folder.to_owned(), validity, true, self.boxes.clone()).await?;
        Ok(messages
            .into_iter()
            .filter(|m| {
                m["id"]
                    .as_str()
                    .and_then(|id| message_id(id).ok())
                    .is_some_and(|id| uids.contains(&id.uid))
            })
            .collect())
    }
}

/// The folder and criteria of a list's mailbox query (`folder:INBOX UNSEEN`,
/// `folder:\Sent`, `folder:"A/B"`), parsed exactly as `imap.list` parses it.
pub(crate) fn mailbox_query(query: &str) -> Result<(String, String)> {
    super::query(query)
}

/// The server and user an account's mail comes from, as resolved parameters
/// name them: what a retained store is bound to.
pub(crate) fn binding(p: &Value) -> String {
    let settings = &p["settings"];
    format!(
        "{}\n{}\n{}",
        settings["imapHost"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase(),
        settings["imapPort"].as_u64().unwrap_or(0),
        settings["username"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase()
    )
}

/// An account's connection parameters, read without changing anything.
pub(crate) async fn resolve(account: &str) -> Result<Value> {
    super::super::resolve_account(
        &json!({"accountId":account,"readOnly":true}),
        "imap.messages",
    )
    .await
}
