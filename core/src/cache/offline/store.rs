//! One account's retained mail in SQLite: mailboxes and their checkpoints,
//! the message inventory and its download state, compact resources and a full
//! text index. Every call is blocking; callers run it off the async runtime.
use super::{DATABASE, FILES, Result, Root};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params, params_from_iter};
use serde_json::{Value, json};
use std::path::PathBuf;

const SCHEMA: i64 = 1;
/// The most extracted body text one message adds to the search index.
const MAX_INDEXED_TEXT: usize = 256 * 1024;

pub(crate) struct Store {
    db: Connection,
    path: PathBuf,
}

/// A mailbox and its synchronization checkpoint.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MailboxRow {
    pub(crate) name: String,
    pub(crate) display: String,
    pub(crate) delimiter: String,
    /// Lowercase special-use roles (`\inbox`, `\sent`, `\trash`, ...).
    pub(crate) roles: Vec<String>,
    pub(crate) validity: Option<u32>,
    pub(crate) uid_next: Option<u32>,
    /// Whether one complete inventory of the mailbox has been recorded.
    pub(crate) inventoried: bool,
}

/// One message as an inventory saw it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub(crate) id: String,
    pub(crate) uid: u32,
    pub(crate) date: i64,
    pub(crate) size: u64,
    pub(crate) labels: Vec<String>,
}

/// A message still to download, newest first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pending {
    pub(crate) id: String,
    pub(crate) mailbox: String,
    pub(crate) uid: u32,
    pub(crate) validity: u32,
    pub(crate) size: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Counts {
    pub(crate) total: u64,
    pub(crate) downloaded: u64,
    pub(crate) failed: u64,
    /// Every listed mailbox has had one complete inventory.
    pub(crate) exact: bool,
}

/// What one downloaded message adds to the store.
pub(crate) struct Kept {
    pub(crate) id: String,
    pub(crate) resource: String,
    pub(crate) row: String,
    pub(crate) sender: String,
    pub(crate) recipients: String,
    pub(crate) subject: String,
    pub(crate) body: String,
}

impl Kept {
    pub(crate) fn bytes(&self) -> u64 {
        (self.resource.len()
            + self.row.len()
            + self.sender.len()
            + self.recipients.len()
            + self.subject.len()
            + self.body.len()) as u64
    }
}

/// Which retained messages a listing shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Filter {
    /// `None` lists every mailbox.
    pub(crate) mailboxes: Option<Vec<String>>,
    pub(crate) unread: Option<bool>,
    pub(crate) starred: Option<bool>,
    /// An FTS5 expression built from quoted terms only.
    pub(crate) text: Option<String>,
    pub(crate) after: Option<i64>,
    pub(crate) before: Option<i64>,
}

fn failed(_: rusqlite::Error) -> &'static str {
    "offline_store_failed"
}

impl Store {
    /// Opens (creating when absent) the account's store. Refuses
    /// (`offline_store_stale`) a store written under another binding epoch.
    pub(crate) fn open(root: &Root, account: &str, epoch: &str) -> Result<Self> {
        let account = account.to_lowercase();
        let dir = root
            .account_dir(&account, true)?
            .ok_or("offline_store_unavailable")?;
        // Owner-only from the first byte: the database is created 0600 before
        // SQLite opens it, and SQLite gives its sidecars the database's mode.
        if crate::platform::private_fs::open_private(&dir, DATABASE, true)?.is_none() {
            crate::platform::private_fs::atomic_replace(&dir, DATABASE, b"")?;
        }
        let checked = |dir: &std::fs::File| -> Result<()> {
            for name in FILES {
                crate::platform::private_fs::open_private(dir, name, true)?;
            }
            Ok(())
        };
        checked(&dir)?;
        let path = root.database_path(&account);
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| "offline_store_unavailable")?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(failed)?;
        schema(&db).map_err(|_| "offline_store_corrupt")?;
        checked(&dir)?;
        let store = Self { db, path };
        match store.meta("epoch")? {
            Some(stored) if stored == epoch => {}
            Some(_) => return Err("offline_store_stale"),
            None => {
                store.set_meta("epoch", epoch)?;
                store.set_meta("account", &account)?;
            }
        }
        if store.meta("account")?.as_deref() != Some(account.as_str()) {
            return Err("offline_store_stale");
        }
        Ok(store)
    }

    pub(crate) fn meta(&self, key: &str) -> Result<Option<String>> {
        self.db
            .query_row("SELECT value FROM account WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(failed)
    }

    pub(crate) fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO account(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [key, value],
            )
            .map(drop)
            .map_err(failed)
    }

    pub(crate) fn mailboxes(&self) -> Result<Vec<MailboxRow>> {
        let mut statement = self
            .db
            .prepare(
                "SELECT name,display,delimiter,roles,validity,uid_next,inventoried FROM mailboxes ORDER BY position,name",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map([], |row| {
                let roles: String = row.get(3)?;
                Ok(MailboxRow {
                    name: row.get(0)?,
                    display: row.get(1)?,
                    delimiter: row.get(2)?,
                    roles: serde_json::from_str(&roles).unwrap_or_default(),
                    validity: row.get(4)?,
                    uid_next: row.get(5)?,
                    inventoried: row.get::<_, i64>(6)? != 0,
                })
            })
            .map_err(failed)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failed)
    }

    /// Records a complete folder listing: new mailboxes are added, known ones
    /// keep their checkpoints, and a mailbox the server no longer lists goes
    /// with its messages. Only a complete listing may be passed.
    pub(crate) fn set_mailboxes(&mut self, listed: &[MailboxRow]) -> Result<()> {
        let tx = self.db.transaction().map_err(failed)?;
        for (position, mailbox) in listed.iter().enumerate() {
            tx.execute(
                "INSERT INTO mailboxes(name,display,delimiter,roles,position) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(name) DO UPDATE SET display=excluded.display,delimiter=excluded.delimiter,roles=excluded.roles,position=excluded.position",
                params![
                    mailbox.name,
                    mailbox.display,
                    mailbox.delimiter,
                    serde_json::to_string(&mailbox.roles).unwrap_or_else(|_| "[]".into()),
                    position as i64
                ],
            )
            .map_err(failed)?;
        }
        let names: Vec<&str> = listed.iter().map(|m| m.name.as_str()).collect();
        let known: Vec<String> = {
            let mut statement = tx.prepare("SELECT name FROM mailboxes").map_err(failed)?;
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(failed)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(failed)?
        };
        for gone in known.iter().filter(|name| !names.contains(&name.as_str())) {
            tx.execute("DELETE FROM messages WHERE mailbox=?1", [gone])
                .map_err(failed)?;
            tx.execute("DELETE FROM mailboxes WHERE name=?1", [gone])
                .map_err(failed)?;
        }
        tx.commit().map_err(failed)
    }

    /// A new UIDVALIDITY: every message recorded under the old one is gone and
    /// the mailbox is inventoried again from nothing.
    pub(crate) fn reset_mailbox(&mut self, name: &str, validity: u32) -> Result<()> {
        let tx = self.db.transaction().map_err(failed)?;
        tx.execute("DELETE FROM messages WHERE mailbox=?1", [name])
            .map_err(failed)?;
        tx.execute(
            "UPDATE mailboxes SET validity=?2,uid_next=NULL,inventoried=0 WHERE name=?1",
            params![name, validity],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)
    }

    /// Starts an inventory pass over one mailbox and returns its scan number.
    /// Messages the pass observes are marked with it; the rest are removed only
    /// when the pass completes.
    pub(crate) fn begin_scan(&mut self, mailbox: &str) -> Result<i64> {
        let tx = self.db.transaction().map_err(failed)?;
        let scan: i64 = tx
            .query_row(
                "SELECT scan FROM mailboxes WHERE name=?1",
                [mailbox],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?
            .ok_or("offline_mailbox_unknown")?;
        tx.execute(
            "UPDATE mailboxes SET scan=?2 WHERE name=?1",
            params![mailbox, scan + 1],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)?;
        Ok(scan + 1)
    }

    /// Records one inventory window in one transaction: new messages become
    /// pending, known ones take their current flags.
    pub(crate) fn record(&mut self, mailbox: &str, scan: i64, entries: &[Entry]) -> Result<()> {
        let tx = self.db.transaction().map_err(failed)?;
        {
            let mut insert = tx
                .prepare_cached(
                    "INSERT INTO messages(id,mailbox,uid,date,size,labels,unread,starred,scan) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
                     ON CONFLICT(id) DO UPDATE SET labels=excluded.labels,unread=excluded.unread,starred=excluded.starred,scan=excluded.scan",
                )
                .map_err(failed)?;
            for entry in entries {
                let has = |label: &str| entry.labels.iter().any(|l| l == label);
                insert
                    .execute(params![
                        entry.id,
                        mailbox,
                        entry.uid,
                        entry.date,
                        entry.size as i64,
                        serde_json::to_string(&entry.labels).unwrap_or_else(|_| "[]".into()),
                        has("UNREAD"),
                        has("STARRED"),
                        scan
                    ])
                    .map_err(failed)?;
            }
        }
        tx.commit().map_err(failed)
    }

    /// Completes an inventory pass: what it did not observe was expunged or
    /// moved away and is removed; the mailbox's checkpoint advances.
    pub(crate) fn finish_scan(
        &mut self,
        mailbox: &str,
        scan: i64,
        uid_next: Option<u32>,
    ) -> Result<u64> {
        let tx = self.db.transaction().map_err(failed)?;
        let removed = tx
            .execute(
                "DELETE FROM messages WHERE mailbox=?1 AND scan<>?2",
                params![mailbox, scan],
            )
            .map_err(failed)?;
        tx.execute(
            "UPDATE mailboxes SET inventoried=1,uid_next=?2 WHERE name=?1",
            params![mailbox, uid_next],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)?;
        Ok(removed as u64)
    }

    /// Records a mailbox's UIDVALIDITY the first time it is seen.
    pub(crate) fn set_validity(&mut self, mailbox: &str, validity: u32) -> Result<()> {
        self.db
            .execute(
                "UPDATE mailboxes SET validity=?2 WHERE name=?1",
                params![mailbox, validity],
            )
            .map(drop)
            .map_err(failed)
    }

    /// The newest messages still to download, across every mailbox.
    pub(crate) fn pending(&self, limit: usize) -> Result<Vec<Pending>> {
        let mut statement = self
            .db
            .prepare_cached(
                "SELECT m.id,m.mailbox,m.uid,b.validity,m.size FROM messages m JOIN mailboxes b ON b.name=m.mailbox
                 WHERE m.state=0 AND b.validity IS NOT NULL ORDER BY m.date DESC,m.id DESC LIMIT ?1",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map([limit as i64], |row| {
                Ok(Pending {
                    id: row.get(0)?,
                    mailbox: row.get(1)?,
                    uid: row.get(2)?,
                    validity: row.get(3)?,
                    size: row.get::<_, i64>(4)?.max(0) as u64,
                })
            })
            .map_err(failed)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failed)
    }

    /// Stores one downloaded message. False when the message left the
    /// inventory meanwhile (expunged, moved, or its mailbox reset).
    pub(crate) fn commit(&mut self, kept: &Kept) -> Result<bool> {
        let tx = self.db.transaction().map_err(failed)?;
        let key: Option<i64> = tx
            .query_row(
                "SELECT key FROM messages WHERE id=?1 AND state<>1",
                [&kept.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        let Some(key) = key else {
            return Ok(false);
        };
        tx.execute(
            "INSERT OR REPLACE INTO resources(key,data) VALUES(?1,?2)",
            params![key, kept.resource],
        )
        .map_err(failed)?;
        tx.execute("DELETE FROM search WHERE rowid=?1", [key])
            .map_err(failed)?;
        tx.execute(
            "INSERT INTO search(rowid,sender,recipients,subject,body) VALUES(?1,?2,?3,?4,?5)",
            params![key, kept.sender, kept.recipients, kept.subject, kept.body],
        )
        .map_err(failed)?;
        tx.execute(
            "UPDATE messages SET state=1,row=?2,bytes=?3,error=NULL WHERE key=?1",
            params![key, kept.row, kept.bytes() as i64],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)?;
        Ok(true)
    }

    /// Records that one message could not be downloaded; it is not retried
    /// until `retry`.
    pub(crate) fn fail(&mut self, id: &str, error: &str) -> Result<()> {
        self.db
            .execute(
                "UPDATE messages SET state=2,attempts=attempts+1,error=?2 WHERE id=?1 AND state=0",
                params![id, error],
            )
            .map(drop)
            .map_err(failed)
    }

    /// Makes every failed message pending again.
    pub(crate) fn retry(&mut self) -> Result<u64> {
        self.db
            .execute("UPDATE messages SET state=0,error=NULL WHERE state=2", [])
            .map(|n| n as u64)
            .map_err(failed)
    }

    pub(crate) fn counts(&self) -> Result<Counts> {
        let (total, downloaded, failed_count): (i64, i64, i64) = self
            .db
            .query_row(
                "SELECT COUNT(*),COALESCE(SUM(state=1),0),COALESCE(SUM(state=2),0) FROM messages",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(failed)?;
        let (mailboxes, incomplete): (i64, i64) = self
            .db
            .query_row(
                "SELECT COUNT(*),COALESCE(SUM(inventoried=0),0) FROM mailboxes",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(failed)?;
        Ok(Counts {
            total: total.max(0) as u64,
            downloaded: downloaded.max(0) as u64,
            failed: failed_count.max(0) as u64,
            exact: mailboxes > 0 && incomplete == 0,
        })
    }

    /// Folds the write-ahead log back into the database and truncates it, so
    /// the space a batch used transiently is returned.
    pub(crate) fn checkpoint(&self) -> Result<()> {
        self.db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(failed)
    }

    /// The disk space the store holds: its live database pages and its
    /// write-ahead log.
    pub(crate) fn bytes_used(&self) -> Result<u64> {
        let pragma = |name: &str| -> Result<i64> {
            self.db
                .query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))
                .map_err(failed)
        };
        let pages = (pragma("page_count")? - pragma("freelist_count")?).max(0) as u64;
        let size = pragma("page_size")?.max(0) as u64;
        let mut wal = self.path.clone().into_os_string();
        wal.push("-wal");
        let wal = std::fs::metadata(wal).map(|m| m.len()).unwrap_or(0);
        Ok(pages * size + wal)
    }

    /// A downloaded message's resource, with its current flags.
    pub(crate) fn resource(&self, id: &str) -> Result<Option<Value>> {
        let found: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT r.data,m.labels FROM messages m JOIN resources r ON r.key=m.key WHERE m.id=?1 AND m.state=1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(failed)?;
        let Some((data, labels)) = found else {
            return Ok(None);
        };
        let mut resource: Value =
            serde_json::from_str(&data).map_err(|_| "offline_store_corrupt")?;
        resource["labelIds"] = serde_json::from_str(&labels).unwrap_or_else(|_| json!([]));
        Ok(Some(resource))
    }

    /// One page of downloaded messages' list rows, newest first, after the
    /// keyset position `after` (date, id). Answers the rows, the position of
    /// the last one when more follow, and how many messages match in all.
    #[allow(clippy::type_complexity)]
    pub(crate) fn list(
        &self,
        filter: &Filter,
        after: Option<(i64, String)>,
        limit: usize,
    ) -> Result<(Vec<Value>, Option<(i64, String)>, u64)> {
        use rusqlite::types::Value as Sql;
        let mut clause = String::from(" FROM messages m WHERE m.state=1");
        let mut args: Vec<Sql> = Vec::new();
        if let Some(mailboxes) = &filter.mailboxes {
            if mailboxes.is_empty() {
                return Ok((Vec::new(), None, 0));
            }
            clause.push_str(" AND m.mailbox IN (");
            for (i, mailbox) in mailboxes.iter().enumerate() {
                clause.push_str(if i == 0 { "?" } else { ",?" });
                args.push(Sql::Text(mailbox.clone()));
            }
            clause.push(')');
        }
        if let Some(unread) = filter.unread {
            clause.push_str(" AND m.unread=?");
            args.push(Sql::Integer(unread as i64));
        }
        if let Some(starred) = filter.starred {
            clause.push_str(" AND m.starred=?");
            args.push(Sql::Integer(starred as i64));
        }
        if let Some(after) = filter.after {
            clause.push_str(" AND m.date>=?");
            args.push(Sql::Integer(after));
        }
        if let Some(before) = filter.before {
            clause.push_str(" AND m.date<?");
            args.push(Sql::Integer(before));
        }
        if let Some(text) = &filter.text {
            clause.push_str(" AND m.key IN (SELECT rowid FROM search WHERE search MATCH ?)");
            args.push(Sql::Text(text.clone()));
        }
        let total: i64 = self
            .db
            .query_row(
                &format!("SELECT COUNT(*){clause}"),
                params_from_iter(args.iter()),
                |row| row.get(0),
            )
            .map_err(|_| "offline_query_failed")?;
        let mut page = clause;
        if let Some((date, id)) = after {
            page.push_str(" AND (m.date<? OR (m.date=? AND m.id<?))");
            args.push(Sql::Integer(date));
            args.push(Sql::Integer(date));
            args.push(Sql::Text(id));
        }
        args.push(Sql::Integer(limit as i64 + 1));
        let mut statement = self
            .db
            .prepare(&format!(
                "SELECT m.date,m.id,m.row,m.labels{page} ORDER BY m.date DESC,m.id DESC LIMIT ?"
            ))
            .map_err(|_| "offline_query_failed")?;
        let rows = statement
            .query_map(params_from_iter(args.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|_| "offline_query_failed")?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| "offline_query_failed")?;
        let more = rows.len() > limit;
        let mut out = Vec::new();
        let mut last = None;
        for (date, id, row, labels) in rows.into_iter().take(limit) {
            let mut row: Value = row
                .as_deref()
                .and_then(|r| serde_json::from_str(r).ok())
                .ok_or("offline_store_corrupt")?;
            row["labelIds"] = serde_json::from_str(&labels).unwrap_or_else(|_| json!([]));
            out.push(row);
            last = Some((date, id));
        }
        Ok((out, if more { last } else { None }, total.max(0) as u64))
    }
}

fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA foreign_keys=ON;
         PRAGMA journal_size_limit=67108864;
         PRAGMA secure_delete=ON;
         CREATE TABLE IF NOT EXISTS account(key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS mailboxes(
             name TEXT PRIMARY KEY, display TEXT NOT NULL, delimiter TEXT NOT NULL,
             roles TEXT NOT NULL, position INTEGER NOT NULL DEFAULT 0,
             validity INTEGER, uid_next INTEGER, scan INTEGER NOT NULL DEFAULT 0,
             inventoried INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS messages(
             key INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE,
             mailbox TEXT NOT NULL REFERENCES mailboxes(name) ON DELETE CASCADE,
             uid INTEGER NOT NULL, date INTEGER NOT NULL, size INTEGER NOT NULL,
             labels TEXT NOT NULL, unread INTEGER NOT NULL, starred INTEGER NOT NULL,
             state INTEGER NOT NULL DEFAULT 0, attempts INTEGER NOT NULL DEFAULT 0,
             error TEXT, row TEXT, bytes INTEGER NOT NULL DEFAULT 0, scan INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS messages_mailbox ON messages(mailbox, date DESC, id DESC);
         CREATE INDEX IF NOT EXISTS messages_work ON messages(state, date DESC, id DESC);
         CREATE INDEX IF NOT EXISTS messages_order ON messages(date DESC, id DESC);
         CREATE TABLE IF NOT EXISTS resources(
             key INTEGER PRIMARY KEY REFERENCES messages(key) ON DELETE CASCADE,
             data TEXT NOT NULL);
         CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(
             sender, recipients, subject, body, content='', contentless_delete=1,
             tokenize='unicode61 remove_diacritics 2');
         CREATE TRIGGER IF NOT EXISTS messages_gone AFTER DELETE ON messages BEGIN
             DELETE FROM search WHERE rowid=old.key;
         END;",
    )?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        db.execute_batch(&format!("PRAGMA user_version={SCHEMA}"))?;
    } else if version != SCHEMA {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(())
}

/// What a downloaded resource adds to the store: the resource as the reader's
/// disk cache keeps it (text and the pictures its HTML shows; attachments as
/// locators), its list row (no body bytes at all) and its searchable text.
pub(crate) fn keep(resource: &Value) -> Result<Kept> {
    let id = resource["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("invalid_message")?
        .to_owned();
    if !resource["payload"].is_object() {
        return Err("invalid_message");
    }
    let kept = crate::message::content::compact_for_cache(resource);
    let mut row = kept.clone();
    strip_bodies(&mut row["payload"], 0, &mut 4096);
    let (summary, body) = match crate::message::content::prepare(resource, 0) {
        Ok(prepared) => (
            prepared["summary"].clone(),
            prepared["body"]["text"].as_str().unwrap_or("").to_owned(),
        ),
        Err(_) => (
            crate::message::content::summarize(&row, 0).map_err(|_| "invalid_message")?,
            String::new(),
        ),
    };
    let person = |v: &Value| {
        format!(
            "{} {}",
            v["name"].as_str().unwrap_or(""),
            v["email"].as_str().unwrap_or("")
        )
        .trim()
        .to_owned()
    };
    let people = |v: &Value| {
        v.as_array()
            .map(|list| list.iter().map(person).collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    };
    let recipients = [people(&summary["to"]), people(&summary["cc"])]
        .join(" ")
        .trim()
        .to_owned();
    let mut body = body;
    if body.len() > MAX_INDEXED_TEXT {
        let mut end = MAX_INDEXED_TEXT;
        while !body.is_char_boundary(end) {
            end -= 1;
        }
        body.truncate(end);
    }
    Ok(Kept {
        id,
        resource: serde_json::to_string(&kept).map_err(|_| "invalid_message")?,
        row: serde_json::to_string(&row).map_err(|_| "invalid_message")?,
        sender: person(&summary["from"]),
        recipients,
        subject: summary["subject"].as_str().unwrap_or("").to_owned(),
        body,
    })
}

fn strip_bodies(part: &mut Value, depth: usize, left: &mut usize) {
    if depth > 12 || *left == 0 {
        return;
    }
    *left -= 1;
    if let Some(body) = part["body"].as_object_mut() {
        body.remove("data");
    }
    if let Some(children) = part["parts"].as_array_mut() {
        for child in children {
            strip_bodies(child, depth + 1, left);
        }
    }
}
