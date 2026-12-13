//! Gmail reads share authentication state between persistent IPC workers.
use super::{gmail_credentials, gmail_http};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

#[path = "gmail_queue.rs"]
mod queue;
#[path = "gmail_resources.rs"]
mod resources;
#[cfg(test)]
#[path = "gmail_tests.rs"]
mod tests;
#[path = "gmail_threads.rs"]
mod threads;
#[path = "gmail_writes.rs"]
mod writes;
struct Token {
    value: String,
    expires: Instant,
    wall_expires: SystemTime,
}

impl Token {
    // Linux's monotonic clock stops during suspend, so a token that expired
    // while the machine slept still looks fresh to `Instant` alone. Wall time
    // catches sleep; the monotonic deadline still bounds reuse if the wall
    // clock moves backwards.
    fn fresh_at(&self, monotonic: Instant, wall: SystemTime) -> bool {
        self.expires > monotonic && self.wall_expires > wall
    }

    fn fresh(&self) -> bool {
        self.fresh_at(Instant::now(), SystemTime::now())
    }
}

// Gmail meters each user at 6,000 quota units a minute per project (Gmail
// API usage limits, developers.google.com/workspace/gmail/api/reference/quota,
// as of May 1, 2026). Every call is paced so that no 60 seconds can spend more
// than the burst plus a minute of refill, 1,000 + 80 × 60 = 5,800 units: a
// screen of trashed conversations reaches Google as a stream rather than a
// burst it answers with 403 rateLimitExceeded, and a cold first page still
// draws from the burst at once.
const QUOTA_UNITS_PER_SECOND: f64 = 80.0;
const QUOTA_BURST: f64 = 1000.0;
// A call whose turn would come after the IPC deadline fails now, as rate
// limited, instead of timing out as a mutation of unknown outcome.
const QUOTA_MAX_WAIT: Duration = Duration::from_secs(15);

struct Quota {
    units: f64,
    refilled: tokio::time::Instant,
}

struct AccountSession {
    valid: AtomicBool,
    token: tokio::sync::Mutex<Option<Arc<Token>>>,
    quota: tokio::sync::Mutex<Quota>,
    /// Attachments named by a full read, by message id, for list rows: a
    /// message's files never change, so each is read once a session.
    files: std::sync::Mutex<HashMap<String, Value>>,
    /// Every quota unit booked, so tests can check what a call was charged.
    #[cfg(test)]
    charged: std::sync::atomic::AtomicU64,
}

impl AccountSession {
    fn new() -> Self {
        AccountSession {
            valid: AtomicBool::new(true),
            token: tokio::sync::Mutex::new(None),
            quota: tokio::sync::Mutex::new(Quota {
                units: QUOTA_BURST,
                refilled: tokio::time::Instant::now(),
            }),
            files: std::sync::Mutex::default(),
            #[cfg(test)]
            charged: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Spends `cost` quota units, waiting for its turn when the bucket is in
    /// debt. The debt is booked under the lock and slept off outside it, so
    /// each caller's wait is its position in the whole queue, not just its
    /// own deficit — which is what lets a hopeless tail fail now.
    async fn pace(&self, cost: u32) -> Result<(), &'static str> {
        self.pace_within(cost, QUOTA_MAX_WAIT).await
    }

    /// The queue drainer has no request deadline to protect and waits it out.
    async fn pace_within(&self, cost: u32, max_wait: Duration) -> Result<(), &'static str> {
        let cost = f64::from(cost).min(QUOTA_BURST);
        let wait = {
            let mut quota = self.quota.lock().await;
            let now = tokio::time::Instant::now();
            let refill = now.duration_since(quota.refilled).as_secs_f64() * QUOTA_UNITS_PER_SECOND;
            quota.units = (quota.units + refill).min(QUOTA_BURST);
            quota.refilled = now;
            let debt = cost - quota.units;
            let wait = Duration::from_secs_f64(debt.max(0.0) / QUOTA_UNITS_PER_SECOND);
            if wait > max_wait {
                return Err("gmail_rate_limited");
            }
            quota.units -= cost;
            #[cfg(test)]
            self.charged.fetch_add(cost as u64, Ordering::SeqCst);
            wait
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        Ok(())
    }

    fn check(&self) -> Result<(), &'static str> {
        if self.valid.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err("gmail_session_invalidated")
        }
    }

    async fn token_with<F: Future<Output = Result<Value, &'static str>>>(
        &self,
        refresh: impl FnOnce() -> F,
    ) -> Result<Arc<Token>, &'static str> {
        self.token_with_clock(refresh, || (Instant::now(), SystemTime::now()))
            .await
    }

    /// `token_with` on a supplied clock, so tests can sleep the machine.
    async fn token_with_clock<F: Future<Output = Result<Value, &'static str>>>(
        &self,
        refresh: impl FnOnce() -> F,
        clock: impl Fn() -> (Instant, SystemTime),
    ) -> Result<Arc<Token>, &'static str> {
        // Refresh coalesces per account. Invalidation never waits on this lock.
        let mut cached = self.token.lock().await;
        self.check()?;
        let (monotonic, wall) = clock();
        if let Some(token) = cached.as_ref().filter(|t| t.fresh_at(monotonic, wall)) {
            return Ok(Arc::clone(token));
        }
        let answer = refresh().await;
        self.check()?;
        let answer = answer?;
        let value = answer["access_token"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 16384 && !s.chars().any(char::is_control))
            .ok_or("gmail_invalid_token")?
            .to_owned();
        let lifetime = answer["expires_in"]
            .as_u64()
            .unwrap_or(3600)
            .min(86400)
            .saturating_sub(60);
        let lifetime = Duration::from_secs(lifetime);
        let (monotonic, wall) = clock();
        let token = Arc::new(Token {
            value,
            expires: monotonic + lifetime,
            wall_expires: wall + lifetime,
        });
        *cached = Some(Arc::clone(&token));
        Ok(token)
    }

    async fn reject(&self, rejected: &Arc<Token>) -> Result<(), &'static str> {
        let mut cached = self.token.lock().await;
        self.check()?;
        // An old 401 cannot evict a new grant, even with identical token bytes.
        if cached
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, rejected))
        {
            *cached = None;
        }
        Ok(())
    }
}

pub struct Session {
    accounts: Mutex<HashMap<String, Arc<AccountSession>>>,
    queue: queue::Queue,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            accounts: Mutex::default(),
            queue: queue::Queue::new(Arc::new(|session, account, job| {
                Box::pin(async move { send_job(&session, &account, &job).await })
            })),
        }
    }
}

/// A fresh access token for a registered account's stored grant.
async fn refresh_grant(account: String) -> Result<Value, &'static str> {
    let (client, refresh) = tokio::task::spawn_blocking(move || {
        let client = gmail_credentials::read_for_account(&account)?;
        let refresh = gmail_credentials::lookup_refresh_token(&client, &account)?;
        Ok::<_, &'static str>((client, refresh))
    })
    .await
    .map_err(|_| "session_failed")??;
    gmail_http::refresh(&client.client_id, &client.client_secret, &refresh).await
}

/// One queued send: token, quota turn, the round trip, and one fresh grant
/// after a 401 — a refused request never ran, so resending cannot double it.
async fn send_job(
    session: &AccountSession,
    account: &str,
    job: &queue::Job,
) -> Result<Value, &'static str> {
    let path: Vec<&str> = job.path.iter().map(String::as_str).collect();
    let mut token = session
        .token_with(|| refresh_grant(account.to_owned()))
        .await?;
    for retry in [true, false] {
        session.pace_within(job.cost, Duration::MAX).await?;
        session.check()?;
        let answer =
            gmail_http::write(job.http.clone(), &path, job.body.as_ref(), &token.value).await;
        session.check()?;
        if answer != Err("gmail_unauthorized") {
            return answer;
        }
        session.reject(&token).await?;
        if retry {
            token = session
                .token_with(|| refresh_grant(account.to_owned()))
                .await?;
        }
    }
    Err("gmail_unauthorized")
}

fn field<'a>(params: &'a Value, key: &str, required: bool) -> Result<&'a str, &'static str> {
    let value = match params.get(key) {
        Some(Value::String(value)) => value.as_str(),
        None if !required => "",
        _ => return Err("invalid_params"),
    };
    validate_field(value, required)?;
    Ok(value)
}

fn validate_field(value: &str, required: bool) -> Result<(), &'static str> {
    if value.len() > 8192
        || value.chars().any(char::is_control)
        || (required && value.trim().is_empty())
    {
        return Err("invalid_params");
    }
    Ok(())
}

/// Quota units Google charges per call, from the Gmail API usage limits.
/// Each method's cost in Gmail quota units, from Google's per-method table
/// (same source as the pacing above). A message read costs three times as much
/// in full as in metadata; see `read_cost`.
fn quota_cost(method: &str) -> u32 {
    match method {
        // getProfile, labels.list / labels.get, settings.sendAs.list
        "gmail.labels" | "gmail.labelCounts" | "gmail.profile" | "gmail.sendAs" => 1,
        // messages.list; each threads.get it leads to is charged separately.
        "gmail.threads" => 5,
        // messages.get in metadata; a full read is charged by `read_cost`.
        "gmail.read" => 20,
        "gmail.attachment" => 20,
        "gmail.trash" => 20,
        // threads.get (format=minimal)
        "gmail.threadDrafts" => 40,
        "gmail.batchModify" => 50,
        "gmail.send" => 100,
        "gmail.saveDraft" | "gmail.deleteDraft" => 10,
        "gmail.updateDraft" => 15,
        // messages.list, drafts.list, messages.modify / untrash, labels.create /
        // update / delete
        _ => 5,
    }
}

/// `gmail.read`: messages.get costs 60 in full, 20 in metadata.
fn read_cost(params: &Value) -> u32 {
    if params.get("full").and_then(Value::as_bool) == Some(false) {
        20
    } else {
        60
    }
}

pub(crate) fn validate_message_id(id: &str) -> Result<(), &'static str> {
    validate_field(id, true)?;
    super::gmail_http::validate_path_part(id).map_err(|_| "invalid_params")
}

impl Session {
    /// Internal, read-only thread context. Never accepts a caller-selected URL.
    #[cfg_attr(
        not(all(feature = "agent", any(target_os = "macos", target_os = "linux"))),
        allow(dead_code)
    )]
    pub(crate) async fn thread_resources(
        &self,
        account: &str,
        id: &str,
    ) -> Result<Vec<Value>, &'static str> {
        if id.is_empty()
            || id.len() > 256
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("invalid_params");
        }
        let accounts = tokio::task::spawn_blocking(crate::account::list_readonly)
            .await
            .map_err(|_| "session_failed")??;
        if !accounts["accounts"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|a| a["id"] == account && a["provider"] == "gmail")
        }) {
            return Err("gmail_account_unknown");
        }
        self.account(account)?.pace(10).await?;
        let answer = self
            .get_with(
                account,
                || refresh_grant(account.to_owned()),
                |token| async move {
                    gmail_http::get(
                        &["threads", id],
                        &[("format".into(), "full".into())],
                        &token,
                    )
                    .await
                },
            )
            .await?;
        let rows = answer["messages"]
            .as_array()
            .filter(|rows| rows.len() <= 100)
            .ok_or("agent_context_too_large")?;
        Ok(rows
            .iter()
            .cloned()
            .map(|row| resources::normalize("gmail.read", row))
            .collect())
    }
    /// The conversations a `messages.list` answer names (each once, newest first), each read with
    /// `threads.get` (`format=metadata`), at most `threads::CONCURRENCY` at a
    /// time and each paced by its own quota cost. Listing order is kept.
    /// Dropping the future drops every request still in flight.
    async fn thread_page(
        &self,
        account: &str,
        answer: &Value,
        query: &str,
    ) -> Result<Value, &'static str> {
        use futures_util::{StreamExt, TryStreamExt};
        let listed = match answer.get("messages") {
            None => &[][..],
            Some(Value::Array(values)) if values.len() <= 100 => values.as_slice(),
            _ => return Err("gmail_invalid_response"),
        };
        // Each conversation once, where its newest listed message falls (the
        // listing is newest first). One also on an earlier page answers the
        // same row again, which the list already holds.
        let mut ids: Vec<String> = Vec::new();
        for message in listed {
            let id = message["threadId"]
                .as_str()
                .filter(|id| gmail_http::validate_path_part(id).is_ok())
                .ok_or("gmail_invalid_response")?;
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_owned());
            }
        }
        let mut metadata = vec![("format".to_owned(), "metadata".to_owned())];
        for header in threads::METADATA_HEADERS {
            metadata.push(("metadataHeaders".into(), (*header).into()));
        }
        let session = self.account(account)?;
        // Futures are lazy: building them all first starts nothing, and
        // `buffered` then runs at most CONCURRENCY of them, in listing order.
        let mut reads = Vec::with_capacity(ids.len());
        for id in ids {
            reads.push(self.thread_metadata(&session, account, id, &metadata));
        }
        let fetched: Vec<Value> = futures_util::stream::iter(reads)
            .buffered(threads::CONCURRENCY)
            .try_collect()
            .await?;
        let include = threads::included_mailboxes(query);
        let now = chrono::Utc::now().timestamp_millis();
        let mut rows = Vec::with_capacity(fetched.len());
        for thread in &fetched {
            if let Some(row) = threads::conversation(thread, include, now)? {
                rows.push(row);
            }
        }
        self.name_files(&session, account, &mut rows, now).await;
        Ok(json!({
            "threads": rows,
            "nextPageToken": answer["nextPageToken"].as_str().unwrap_or(""),
            "resultSizeEstimate": answer["resultSizeEstimate"].as_u64().unwrap_or(0),
        }))
    }

    /// Attachments for the page's conversations that have some
    /// (`attachmentProbe`, which never leaves the core): names already read
    /// this session, else up to `FILES_PER_PAGE` full reads; a conversation
    /// still unnamed keeps `hasAttachments`, a bare paperclip. A failed read
    /// leaves its row as it was: names are a nicety, never the page's error.
    async fn name_files(&self, session: &AccountSession, account: &str, rows: &mut [Value], now: i64) {
        use futures_util::StreamExt;
        let mut wanted: Vec<(usize, String)> = Vec::new();
        for (index, row) in rows.iter_mut().enumerate() {
            let Some(probe) = row
                .as_object_mut()
                .and_then(|o| o.remove("attachmentProbe"))
                .and_then(|v| v.as_str().map(str::to_owned))
            else {
                continue;
            };
            if row["attachmentCount"].as_u64().unwrap_or(0) > 0 {
                continue;
            }
            let known = session.files.lock().ok().and_then(|f| f.get(&probe).cloned());
            match known {
                Some(files) => apply_files(row, &files),
                None => {
                    row["hasAttachments"] = json!(true);
                    if wanted.len() < threads::FILES_PER_PAGE
                        && gmail_http::validate_path_part(&probe).is_ok()
                    {
                        wanted.push((index, probe));
                    }
                }
            }
        }
        let reads = wanted.into_iter().map(|(index, id)| async move {
            (index, id.clone(), self.message_files(session, account, &id, now).await)
        });
        let read: Vec<_> = futures_util::stream::iter(reads)
            .buffer_unordered(threads::CONCURRENCY)
            .collect()
            .await;
        for (index, id, files) in read {
            let Ok(files) = files else { continue };
            if let Ok(mut cache) = session.files.lock() {
                if cache.len() >= 5000 {
                    cache.clear();
                }
                cache.insert(id, files.clone());
            }
            apply_files(&mut rows[index], &files);
        }
    }

    /// One message read in full for its attachments: `{attachmentCount, attachments}`.
    async fn message_files(
        &self,
        session: &AccountSession,
        account: &str,
        id: &str,
        now: i64,
    ) -> Result<Value, &'static str> {
        session.pace(threads::FULL_GET_COST).await?;
        let path = ["messages", id];
        let full = [("format".to_owned(), "full".to_owned())];
        let full = &full;
        let message = self
            .get_with(
                account,
                || refresh_grant(account.to_owned()),
                |token| async move { gmail_http::get(&path, full, &token).await },
            )
            .await?;
        if message["id"].as_str() != Some(id) {
            return Err("gmail_invalid_response");
        }
        let summary = crate::message::content::summarize(&message, now)?;
        Ok(json!({
            "attachmentCount": summary["attachmentCount"].as_u64().unwrap_or(0),
            "attachments": summary["attachments"].as_array().cloned().unwrap_or_default(),
        }))
    }

    /// One `threads.get` in metadata format, paced at its own quota cost.
    async fn thread_metadata(
        &self,
        session: &AccountSession,
        account: &str,
        id: String,
        metadata: &[(String, String)],
    ) -> Result<Value, &'static str> {
        session.pace(threads::THREAD_GET_COST).await?;
        let path = ["threads", id.as_str()];
        let thread = self
            .get_with(
                account,
                || refresh_grant(account.to_owned()),
                |token| async move { gmail_http::get(&path, metadata, &token).await },
            )
            .await?;
        if thread["id"].as_str() != Some(id.as_str()) {
            return Err("gmail_invalid_response");
        }
        Ok(thread)
    }

    fn account(&self, account: &str) -> Result<Arc<AccountSession>, &'static str> {
        let mut accounts = self.accounts.lock().map_err(|_| "session_failed")?;
        if let Some(session) = accounts.get(account) {
            return Ok(Arc::clone(session));
        }
        if accounts.len() >= 32 {
            accounts.retain(|_, session| {
                Arc::strong_count(session) > 1
                    || session.token.try_lock().map_or(true, |token| {
                        token.as_ref().is_some_and(|token| token.fresh())
                    })
            });
        }
        if accounts.len() >= 32 {
            return Err("gmail_session_limit");
        }
        let session = Arc::new(AccountSession::new());
        accounts.insert(account.into(), Arc::clone(&session));
        Ok(session)
    }

    async fn get_with<R, G>(
        &self,
        account: &str,
        refresh: impl Fn() -> R,
        get: impl Fn(String) -> G,
    ) -> Result<Value, &'static str>
    where
        R: Future<Output = Result<Value, &'static str>>,
        G: Future<Output = Result<Value, &'static str>>,
    {
        let session = self.account(account)?;
        let token = session.token_with(&refresh).await?;
        session.check()?;
        let answer = get(token.value.clone()).await;
        session.check()?;
        if answer != Err("gmail_unauthorized") {
            return answer;
        }
        session.reject(&token).await?;
        let replacement = session.token_with(refresh).await?;
        session.check()?;
        let answer = get(replacement.value.clone()).await;
        session.check()?;
        if answer == Err("gmail_unauthorized") {
            session.reject(&replacement).await?;
        }
        answer
    }

    /// Native sibling services may reuse only a registered Gmail account's grant.
    pub async fn access_token(&self, account: &str) -> Result<String, &'static str> {
        let account = field(&json!({"accountId": account}), "accountId", true)?.to_lowercase();
        let accounts = tokio::task::spawn_blocking(crate::account::list)
            .await
            .map_err(|_| "session_failed")??;
        if !accounts["accounts"].as_array().is_some_and(|entries| {
            entries
                .iter()
                .any(|a| a["id"] == account && a["provider"] == "gmail")
        }) {
            return Err("gmail_account_unknown");
        }
        let session = self.account(&account)?;
        let token = session.token_with(|| refresh_grant(account)).await?;
        session.check()?;
        Ok(token.value.clone())
    }

    /// Settlements of queued mutations, as `gmail.settled` notifications.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.queue.subscribe()
    }

    pub fn shutdown(&self) {
        self.queue.shutdown();
    }

    /// The RPC surface: a message mutation answers with a ticket at once.
    /// The in-process surface: a message mutation answers when it has landed.
    pub async fn call_settled(&self, method: &str, params: &Value) -> Result<Value, &'static str> {
        if !queue::queued(method) {
            return self.call(method, params).await;
        }
        let (_, outcome) = self.enqueue_write(method, params).await?;
        outcome.await.map_err(|_| "gmail_queue_dropped")?
    }

    pub async fn call(&self, method: &str, params: &Value) -> Result<Value, &'static str> {
        if queue::queued(method) {
            let (ticket, _outcome) = self.enqueue_write(method, params).await?;
            return Ok(json!({"queued":true,"ticket":ticket.to_string()}));
        }
        if writes::supports(method) {
            return self
                .write_call(method, params, &mut super::SendPhase::default())
                .await;
        }
        let allowed: &[&str] = match method {
            "gmail.invalidate" => &["accountId"],
            "gmail.labels" | "gmail.profile" | "gmail.sendAs" => &["accountId"],
            "gmail.labelCounts" => &["accountId", "id"],
            "gmail.list" | "gmail.threads" => &["accountId", "query", "pageSize", "pageToken"],
            "gmail.read" => &["accountId", "id", "full"],
            "gmail.attachment" => &["accountId", "messageId", "attachmentId"],
            "gmail.threadDrafts" => &["accountId", "threadId"],
            _ => return Err("unknown_method"),
        };
        if params
            .as_object()
            .ok_or("invalid_params")?
            .keys()
            .any(|k| !allowed.contains(&k.as_str()))
        {
            return Err("invalid_params");
        }
        let account = field(params, "accountId", true)?.to_lowercase();
        if method == "gmail.invalidate" {
            // Cache eviction, not keyring logout or an IPC ordering barrier.
            // New calls can authenticate again. In-flight HTTP cannot be recalled;
            // retired leases refuse its result and never refresh for a retry.
            if let Some(session) = self
                .accounts
                .lock()
                .map_err(|_| "session_failed")?
                .remove(&account)
            {
                session.valid.store(false, Ordering::Release);
            }
            self.queue.invalidate(&account);
            return Ok(json!({"invalidated":true}));
        }
        let mut query = Vec::new();
        let path = match method {
            "gmail.labels" => vec!["labels"],
            "gmail.labelCounts" => vec!["labels", field(params, "id", true)?],
            "gmail.profile" => vec!["profile"],
            "gmail.sendAs" => vec!["settings", "sendAs"],
            "gmail.list" | "gmail.threads" => {
                let size = match params.get("pageSize") {
                    None => 25,
                    Some(value) => value
                        .as_u64()
                        .filter(|n| (1..=100).contains(n))
                        .ok_or("invalid_params")?,
                };
                query.push(("q".into(), field(params, "query", false)?.trim().into()));
                query.push(("maxResults".into(), size.to_string()));
                query.push((
                    "pageToken".into(),
                    field(params, "pageToken", false)?.into(),
                ));
                // Conversations too are found by listing messages: Gmail
                // sorts messages by date, but its threads.list places a
                // conversation by its first message, so a long one answered
                // today would sit pages down, among the day it began.
                vec!["messages"]
            }
            "gmail.read" => {
                let full = match params.get("full") {
                    None => true,
                    Some(Value::Bool(v)) => *v,
                    _ => return Err("invalid_params"),
                };
                query.push((
                    "format".into(),
                    if full { "full" } else { "metadata" }.into(),
                ));
                if !full {
                    for header in ["From", "To", "Subject", "Date", "List-Unsubscribe"] {
                        query.push(("metadataHeaders".into(), header.into()));
                    }
                }
                vec!["messages", field(params, "id", true)?]
            }
            "gmail.threadDrafts" => {
                // Metadata only: labels, snippet and date, never a body.
                query.push(("format".into(), "minimal".into()));
                vec!["threads", field(params, "threadId", true)?]
            }
            _ => vec![
                "messages",
                field(params, "messageId", true)?,
                "attachments",
                field(params, "attachmentId", true)?,
            ],
        };
        // Resolve the registered provider before any credential or network read.
        let accounts = tokio::task::spawn_blocking(crate::account::list_readonly)
            .await
            .map_err(|_| "session_failed")??;
        if !accounts["accounts"].as_array().is_some_and(|entries| {
            entries
                .iter()
                .any(|a| a["id"] == account && a["provider"] == "gmail")
        }) {
            return Err("gmail_account_unknown");
        }
        let cost = if method == "gmail.read" {
            read_cost(params)
        } else {
            quota_cost(method)
        };
        self.account(&account)?.pace(cost).await?;
        let answer = self
            .get_with(
                &account,
                || refresh_grant(account.clone()),
                |token| {
                    let path = &path;
                    let query = &query;
                    async move { gmail_http::get(path, query, &token).await }
                },
            )
            .await?;
        if method == "gmail.threads" {
            let query = field(params, "query", false)?.trim();
            return self.thread_page(&account, &answer, query).await;
        }
        if method != "gmail.list" {
            return Ok(resources::normalize(method, answer));
        }
        let messages = match answer.get("messages") {
            None => Vec::new(),
            Some(Value::Array(values)) => values.clone(),
            _ => return Err("gmail_invalid_response"),
        };
        let mut ids = Vec::new();
        let mut threads = Vec::new();
        for message in messages {
            let id = message["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("gmail_invalid_response")?;
            ids.push(id.to_owned());
            threads.push(message["threadId"].as_str().unwrap_or("").to_owned());
        }
        Ok(
            json!({"ids":ids,"threadIds":threads,"nextPageToken":answer["nextPageToken"].as_str().unwrap_or(""),"estimate":answer["resultSizeEstimate"].as_u64().unwrap_or(0)}),
        )
    }
}

/// A conversation row takes the attachments a full read named.
fn apply_files(row: &mut Value, files: &Value) {
    let count = files["attachmentCount"].as_u64().unwrap_or(0);
    row["attachmentCount"] = json!(count);
    row["attachments"] = files["attachments"].clone();
    row["hasAttachments"] = json!(count > 0);
}
