//! Native reader pipeline. Raw resources and sender HTML never form UI requests.
use super::Session;
use crate::{cache, message};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Notify;
const MAX_BYTES: usize = 64 * 1024 * 1024;
#[derive(Default)]
pub(super) struct ReaderStore {
    entries: VecDeque<Entry>,
    bytes: usize,
    sequence: u64,
    jobs: HashMap<(String, String), Job>,
    cancelled: VecDeque<Cancelled>,
}
struct Cancelled {
    key: (String, String),
    at: Instant,
}
struct Entry {
    account: String,
    id: String,
    key: String,
    prepared: Arc<Prepared>,
    bytes: usize,
    /// When the provider returned the message, for an entry prepared from a
    /// live read; `None` for one prepared from the disk cache, which never
    /// stands in for a live read (its copy may be days old).
    fetched: Option<Instant>,
    /// The account's cache generation the message was read under: an entry
    /// from before the account's caches were cleared is never served.
    generation: u64,
}
/// Whether what was read or prepared under `generation` may still be shown:
/// not once the account's caches were cleared (signed out, removed, bound to
/// another mailbox). A render made meanwhile is dropped from the render cache.
fn current_generation(
    account: &str,
    generation: u64,
    renders: &Arc<Mutex<cache::render::RenderCache>>,
) -> Result<(), &'static str> {
    if cache::generation(account) == generation {
        return Ok(());
    }
    if let Ok(mut renders) = renders.lock() {
        renders.invalidate(account, None);
    }
    Err("reader_cancelled")
}
/// How long a prepared message is shown again on reopen without reading it
/// from the provider: its body never changes, but its flags may.
const REUSE_FOR: Duration = Duration::from_secs(15 * 60);
struct Prepared {
    source: String,
    base: Value,
    source_hash: [u8; 32],
    fallback: Option<(Arc<Value>, i64)>,
    // The message's own pictures (`cid:` parts) as checked data URIs keyed by
    // Content-ID. Prepared once at open: the part bytes are not kept after it.
    inline: Arc<Value>,
}
impl Prepared {
    fn bytes(&self) -> Result<usize, &'static str> {
        let inline = inline_bytes(&self.inline);
        if let Some((resource, _)) = &self.fallback {
            return Ok(serde_json::to_vec(resource.as_ref())
                .map_err(|_| "invalid_message")?
                .len()
                + inline);
        }
        Ok(self.source.len()
            + inline
            + serde_json::to_vec(&self.base)
                .map_err(|_| "invalid_message")?
                .len())
    }
}
fn inline_bytes(inline: &Value) -> usize {
    inline
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(k, v)| k.len() + v.as_str().map_or(0, str::len))
                .sum()
        })
        .unwrap_or(0)
}
/// Every embedded picture of one message the reader may draw, as data URIs.
/// Each is sniffed, shrunk and refused exactly as a fetched picture is; the
/// set is bounded so three copies of it (sanitized, reading and plain-text
/// marker views) still fit one reader response.
async fn inline_image_data(resource: Arc<Value>) -> Value {
    const MAX_TOTAL: usize = 8 * 1024 * 1024;
    let parts = tokio::task::spawn_blocking(move || message::content::inline_images(&resource))
        .await
        .unwrap_or_default();
    let mut out = serde_json::Map::new();
    let mut total = 0usize;
    for (id, bytes) in parts {
        let Ok(uri) = crate::public_http::embedded_image(bytes).await else {
            continue;
        };
        if !message::html::is_raster_data_image(&uri) || uri.len() > MAX_TOTAL - total {
            continue;
        }
        total += uri.len();
        out.insert(id, Value::String(uri));
    }
    Value::Object(out)
}
#[derive(Clone)]
struct Job {
    live: Arc<Mutex<bool>>,
    cancelled: Arc<Notify>,
}
impl Job {
    fn current(&self) -> Result<(), &'static str> {
        if *self.live.lock().map_err(|_| "session_failed")? {
            Ok(())
        } else {
            Err("reader_cancelled")
        }
    }
}
impl ReaderStore {
    fn put(
        &mut self,
        account: &str,
        id: &str,
        prepared: Arc<Prepared>,
        fetched: Option<Instant>,
        generation: u64,
    ) -> Result<String, &'static str> {
        if cache::generation(account) != generation {
            return Err("reader_cancelled");
        }
        let bytes = prepared.bytes()?;
        if bytes > MAX_BYTES {
            return Err("reader_resource_too_large");
        }
        while self.bytes + bytes > MAX_BYTES
            || self.entries.len() >= 64
            || self.entries.iter().filter(|v| v.account == account).count() >= 12
        {
            let at = self
                .entries
                .iter()
                .position(|v| v.account == account)
                .unwrap_or(0);
            if let Some(old) = self.entries.remove(at) {
                self.bytes -= old.bytes;
            } else {
                break;
            }
        }
        self.sequence = self.sequence.checked_add(1).ok_or("session_failed")?;
        let key = self.sequence.to_string();
        self.bytes += bytes;
        self.entries.push_back(Entry {
            account: account.into(),
            id: id.into(),
            key: key.clone(),
            prepared,
            bytes,
            fetched,
            generation,
        });
        Ok(key)
    }
    #[cfg(test)]
    fn put_now(
        &mut self,
        account: &str,
        id: &str,
        prepared: Arc<Prepared>,
        fetched: Option<Instant>,
    ) -> Result<String, &'static str> {
        self.put(account, id, prepared, fetched, cache::generation(account))
    }
    /// The prepared entry of a message most recently read from its provider,
    /// within `REUSE_FOR` and the account's current cache generation, with its
    /// key and generation: a reopen renders it again instead of reading the
    /// message. An entry prepared from the disk cache never counts, and the
    /// latest fetch wins however recently an older one was rendered.
    fn reusable(&mut self, account: &str, id: &str) -> Option<(Arc<Prepared>, String, u64)> {
        let generation = cache::generation(account);
        let at = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                v.account == account
                    && v.id == id
                    && v.generation == generation
                    && v.fetched.is_some_and(|at| at.elapsed() < REUSE_FOR)
            })
            .max_by_key(|(_, v)| v.fetched)
            .map(|(at, _)| at)?;
        let entry = self.entries.remove(at)?;
        let found = (entry.prepared.clone(), entry.key.clone(), entry.generation);
        self.entries.push_back(entry);
        Some(found)
    }
    /// Drops every prepared entry of an account, as its disk caches are, and
    /// cancels its reads in flight: none of them can store what it read (in
    /// memory or on disk) once the account's caches were cleared.
    pub(super) fn forget(&mut self, account: &str) {
        let account = account.to_lowercase();
        for ((owner, _), job) in &self.jobs {
            if *owner == account {
                if let Ok(mut live) = job.live.lock() {
                    *live = false;
                }
                job.cancelled.notify_one();
            }
        }
        let bytes: usize = self
            .entries
            .iter()
            .filter(|v| v.account == account)
            .map(|v| v.bytes)
            .sum();
        self.entries.retain(|v| v.account != account);
        self.bytes -= bytes;
    }
    fn get(
        &mut self,
        account: &str,
        id: &str,
        key: &str,
    ) -> Result<(Arc<Prepared>, u64), &'static str> {
        let generation = cache::generation(account);
        let at = self
            .entries
            .iter()
            .position(|v| {
                v.account == account && v.id == id && v.key == key && v.generation == generation
            })
            .ok_or("reader_source_expired")?;
        let entry = self.entries.remove(at).ok_or("reader_source_expired")?;
        let value = (entry.prepared.clone(), entry.generation);
        self.entries.push_back(entry);
        Ok(value)
    }
}
struct Registration {
    store: Arc<Mutex<ReaderStore>>,
    key: (String, String),
    live: Arc<Mutex<bool>>,
}
impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut live) = self.live.lock() {
            *live = false;
        }
        if let Ok(mut store) = self.store.lock() {
            store.jobs.remove(&self.key);
        }
    }
}
fn field<'a>(p: &'a Value, key: &str) -> Result<&'a str, &'static str> {
    p[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .ok_or("invalid_params")
}
async fn registered(account: &str) -> Result<String, &'static str> {
    let list = tokio::task::spawn_blocking(crate::account::list_readonly)
        .await
        .map_err(|_| "worker_failed")??;
    list["accounts"]
        .as_array()
        .and_then(|rows| rows.iter().find(|v| v["id"] == account))
        .and_then(|v| v["provider"].as_str())
        .map(str::to_owned)
        .ok_or("reader_account_unknown")
}
impl Session {
    /// Drops every copy of an account's messages: the prepared ones (its reads
    /// in flight cancelled, so none stores what it read) and the disk caches
    /// of messages and bodies. Cancelled again after the files go, for a read
    /// begun meanwhile.
    pub(super) async fn forget_messages(&self, account: &str) -> Result<(), &'static str> {
        if account.is_empty() {
            return Ok(());
        }
        self.reader
            .lock()
            .map_err(|_| "session_failed")?
            .forget(account);
        let cleared = self.queries.clear_messages(account).await;
        // Kept mail goes too: its downloads stop and its store is deleted.
        let retained = self.offline.forget(account).await;
        self.reader
            .lock()
            .map_err(|_| "session_failed")?
            .forget(account);
        // A file that could not be deleted is reported: its generation (or
        // binding epoch) is already withdrawn, so it is never served, but the
        // caller should know.
        cleared.and(retained)
    }
    /// The attachment locators of the reader's cached copy of the message an
    /// `imap.attachment(s)` call names; none when nothing is cached.
    pub(super) async fn attachment_locators(
        &self,
        params: &Value,
    ) -> HashMap<String, crate::providers::imap::Locator> {
        let (Some(account), Some(id)) =
            (params["accountId"].as_str(), params["messageId"].as_str())
        else {
            return HashMap::new();
        };
        match cache::resource::read(&account.to_lowercase(), id).await {
            Ok(Some(resource)) => crate::providers::imap::locators(&resource),
            _ => match self.offline.resource(account, id).await {
                Some(resource) => crate::providers::imap::locators(&resource),
                None => HashMap::new(),
            },
        }
    }
    /// Internal full-resource read shared with AI context; never an IPC result.
    pub(crate) async fn fetch_resource(
        &self,
        account: &str,
        id: &str,
    ) -> Result<Value, &'static str> {
        cache::validate_params(&json!({"accountId":account,"id":id}), true)?;
        let provider = registered(account).await?;
        let value = match provider.as_str() {
            "gmail" => {
                self.gmail
                    .call(
                        "gmail.read",
                        &json!({"accountId":account,"id":id,"full":true}),
                    )
                    .await?
            }
            "jmap" => self
                .jmap
                .call(
                    "jmap.read",
                    &json!({"accountId":account,"id":id,"full":true}),
                )
                .await?["data"]
                .clone(),
            "hey" => {
                let program = crate::providers::hey_access::program()?;
                let params = crate::providers::hey_access::checked_params(
                    &json!({"accountId":account,"id":id,"program":program}),
                )
                .await?;
                crate::providers::hey::call("hey.read", &params).await?
            }
            "imap" | "outlook" => {
                let response = crate::providers::imap::call(
                    "imap.messages",
                    // A large message is read part by part: its text and the
                    // pictures its HTML shows, attachments as locators that
                    // `imap.attachment` fetches on their own.
                    &json!({"accountId":account,"ids":[id],"full":true,"parts":true,"progressive":false,"readOnly":true}),
                )
                .await?;
                response["messages"]
                    .as_array()
                    .and_then(|v| v.iter().find(|v| v["id"] == id))
                    .cloned()
                    .ok_or_else(|| missing_reason(&response["warning"]))?
            }
            "m365" => {
                crate::providers::m365::call(
                    "m365.read",
                    &json!({"accountId":account,"id":id,"full":true}),
                )
                .await?
            }
            _ => return Err("reader_provider_unknown"),
        };
        if value["id"] != id || !value["payload"].is_object() {
            return Err("reader_message_mismatch");
        }
        Ok(value)
    }
    pub(super) async fn reader_call(
        &self,
        method: &str,
        params: &Value,
    ) -> Result<Value, &'static str> {
        let account = field(params, "accountId")?.to_lowercase();
        if method == "reader.cancel" {
            let request = field(params, "requestId")?;
            let mut store = self.reader.lock().map_err(|_| "session_failed")?;
            let key = (account, request.into());
            if let Some(job) = store.jobs.get(&key) {
                *job.live.lock().map_err(|_| "session_failed")? = false;
                job.cancelled.notify_one();
            }
            store
                .cancelled
                .retain(|item| item.at.elapsed() < Duration::from_secs(60));
            if !store.cancelled.iter().any(|item| item.key == key) {
                if store.cancelled.len() >= 256 {
                    store.cancelled.pop_front();
                }
                store.cancelled.push_back(Cancelled {
                    key,
                    at: Instant::now(),
                });
            }
            return Ok(json!({"cancelled":true}));
        }
        let id = field(params, "id")?.to_owned();
        cache::validate_params(&json!({"accountId":account,"id":id}), true)?;
        let now = params
            .get("now")
            .and_then(Value::as_i64)
            .ok_or("invalid_params")?;
        let options = params
            .get("options")
            .filter(|v| v.is_object())
            .cloned()
            .ok_or("invalid_params")?;
        if method == "reader.render" {
            registered(&account).await?;
            let key = field(params, "readerKey")?;
            let prepared = self
                .reader
                .lock()
                .map_err(|_| "session_failed")?
                .get(&account, &id, key)?;
            let (prepared, generation) = prepared;
            let key = key.to_owned();
            let renders = self.renders.clone();
            return tokio::task::spawn_blocking(move || {
                let result = render_prepared(
                    prepared.as_ref(),
                    &account,
                    &id,
                    &key,
                    options,
                    &renders,
                    None,
                )?;
                // Cleared while it rendered: the render is not shown.
                current_generation(&account, generation, &renders)?;
                Ok(result)
            })
            .await
            .map_err(|_| "worker_failed")?;
        }
        if method != "reader.open" {
            return Err("unknown_method");
        }
        let request = field(params, "requestId")?.to_owned();
        let cache_only = params
            .get("cacheOnly")
            .and_then(Value::as_bool)
            .ok_or("invalid_params")?;
        let job = Job {
            live: Arc::new(Mutex::new(true)),
            cancelled: Arc::new(Notify::new()),
        };
        let key = (account.clone(), request);
        {
            let mut store = self.reader.lock().map_err(|_| "session_failed")?;
            store
                .cancelled
                .retain(|item| item.at.elapsed() < Duration::from_secs(60));
            if store.cancelled.iter().any(|item| item.key == key) {
                return Err("reader_cancelled");
            }
            if store.jobs.len() >= 64 || store.jobs.contains_key(&key) {
                return Err("reader_request_limit");
            }
            store.jobs.insert(key.clone(), job.clone());
        }
        let _registration = Registration {
            store: self.reader.clone(),
            key,
            live: job.live.clone(),
        };
        // A Microsoft 365 message is up to 24 MiB and is allowed a minute for the body. Every other
        // provider stays on the 25 seconds a listing uses.
        let allowance = if account.starts_with("m365:") {
            Duration::from_secs(80)
        } else {
            Duration::from_secs(25)
        };
        // Everything this open reads belongs to the account's current cache
        // generation; a clear meanwhile refuses its writes and its result.
        let generation = cache::generation(&account);
        let operation = async {
            registered(&account).await?;
            job.current()?;
            // A message prepared moments ago is shown again without reading it
            // from the provider: no body bytes cross the network on reopen.
            let reuse = if cache_only {
                None
            } else {
                self.reader
                    .lock()
                    .map_err(|_| "session_failed")?
                    .reusable(&account, &id)
            };
            if let Some((prepared, key, generation)) = reuse {
                let renders = self.renders.clone();
                let job = job.clone();
                let (account, id, options) = (account.clone(), id.clone(), options.clone());
                return tokio::task::spawn_blocking(move || {
                    let mut result = render_prepared(
                        prepared.as_ref(),
                        &account,
                        &id,
                        &key,
                        options,
                        &renders,
                        Some(&job.live),
                    )?;
                    message::content::retime(&mut result["nativeSummary"], now);
                    message::content::retime(&mut result["nativeContent"]["summary"], now);
                    cached_invite(&mut result, &account, &id);
                    job.current()?;
                    current_generation(&account, generation, &renders)?;
                    Ok(result)
                })
                .await
                .map_err(|_| "worker_failed")?;
            }
            let (resource, fetched) = if cache_only {
                // Kept mail first: it is complete and outlives the disposable
                // cache. Neither touches the network.
                let resource = match self.offline.resource(&account, &id).await {
                    Some(resource) => Some(resource),
                    None => cache::resource::read(&account, &id).await?,
                };
                (resource, None)
            } else {
                (
                    Some(self.fetch_resource(&account, &id).await?),
                    Some(Instant::now()),
                )
            };
            job.current()?;
            let Some(resource) = resource else {
                return Ok(Value::Null);
            };
            if !cache_only {
                // Persistence failure does not discard a valid live read. Guarded
                // writes cannot land after an explicit reader cancellation. An
                // IMAP message is kept with its attachments as locators only:
                // `imap.attachment` fetches a file's own section when asked.
                let kept = if account.starts_with("imap:") || account.starts_with("outlook:") {
                    message::content::compact_for_cache(&resource)
                } else {
                    resource.clone()
                };
                let _ = cache::resource::put_guarded(
                    &account,
                    &id,
                    &kept,
                    job.live.clone(),
                    generation,
                )
                .await;
            }
            let renders = self.renders.clone();
            let store = self.reader.clone();
            let resource = Arc::new(resource);
            // The size gate the prepared message has to pass anyway, first:
            // a resource that will be refused costs no picture decoding.
            let size = serde_json::to_vec(resource.as_ref())
                .map_err(|_| "invalid_message")?
                .len();
            if size > MAX_BYTES {
                return Err("reader_resource_too_large");
            }
            let inline = Arc::new(inline_image_data(resource.clone()).await);
            job.current()?;
            let job = job.clone();
            tokio::task::spawn_blocking(move || {
                job.current()?;
                let prepared = Arc::new(prepare_for_store_sized(
                    resource.clone(),
                    &id,
                    now,
                    MAX_BYTES,
                    inline,
                    size,
                )?);
                let mut store_guard = store.lock().map_err(|_| "session_failed")?;
                let live_guard = job.live.lock().map_err(|_| "session_failed")?;
                if !*live_guard {
                    return Err("reader_cancelled");
                }
                let key = store_guard.put(&account, &id, prepared.clone(), fetched, generation)?;
                drop(live_guard);
                drop(store_guard);
                let result = render_prepared(
                    prepared.as_ref(),
                    &account,
                    &id,
                    &key,
                    options,
                    &renders,
                    Some(&job.live),
                )?;
                let mut result = result;
                cached_invite(&mut result, &account, &id);
                job.current()?;
                current_generation(&account, generation, &renders)?;
                Ok(result)
            })
            .await
            .map_err(|_| "worker_failed")?
        };
        let result = tokio::select! {result=tokio::time::timeout(allowance,operation)=>result.unwrap_or(Err("reader_timeout")),_=job.cancelled.notified()=>Err("reader_cancelled")};
        if result.is_err() {
            *job.live.lock().map_err(|_| "session_failed")? = false;
        }
        result
    }
}
/// One picture attachment prepared for the image viewer: sniffed, shrunk and
/// refused exactly like a fetched picture, and returned as a data URI. With
/// `data` the caller hands over bytes the provider already returned; with
/// `accountId`, `id` and `attachmentId` the bytes come from the cached message
/// resource and nothing touches the network, so a thumbnail never costs a
/// download. A resource that carries only the part's locator answers
/// `attachment_image_unavailable`.
pub(super) async fn attachment_image(params: &Value) -> Result<Value, &'static str> {
    let fields = params.as_object().ok_or("invalid_params")?;
    let bytes = if let Some(data) = fields.get("data") {
        if fields.len() != 1 {
            return Err("invalid_params");
        }
        let data = data.as_str().ok_or("invalid_params")?.to_owned();
        tokio::task::spawn_blocking(move || crate::attachment::decode(&data))
            .await
            .map_err(|_| "worker_failed")??
    } else {
        if fields.len() != 3 {
            return Err("invalid_params");
        }
        let account = field(params, "accountId")?.to_lowercase();
        let id = field(params, "id")?.to_owned();
        let wanted = field(params, "attachmentId")?.to_owned();
        cache::validate_params(&json!({"accountId":account,"id":id}), true)?;
        let resource = cache::resource::read(&account, &id)
            .await?
            .ok_or("attachment_image_unavailable")?;
        tokio::task::spawn_blocking(move || message::content::attachment_bytes(&resource, &wanted))
            .await
            .map_err(|_| "worker_failed")?
            .ok_or("attachment_image_unavailable")?
    };
    Ok(json!({"data":crate::public_http::embedded_image(bytes).await?}))
}
fn prepare(
    resource: &Value,
    id: &str,
    now: i64,
    inline: Arc<Value>,
) -> Result<Prepared, &'static str> {
    let mut prepared = message::content::prepare_for_render(resource, now)?;
    let source = prepared
        .as_object_mut()
        .ok_or("invalid_message")?
        .remove("html")
        .and_then(|v| {
            if let Value::String(source) = v {
                Some(source)
            } else {
                None
            }
        })
        .unwrap_or_default();
    let has_html = !source.is_empty();
    // Only calendar material and header metadata cross for existing invitation /
    // unsubscribe views. MIME body and file octets remain in the native store.
    fn calendars(
        part: &Value,
        depth: usize,
        left: &mut usize,
        out: &mut Vec<Value>,
    ) -> Result<(), &'static str> {
        if depth > 32 || *left == 0 {
            return Err("too_many_mime_parts");
        }
        *left -= 1;
        if part["mimeType"]
            .as_str()
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("text/calendar")
        {
            let mut leaf = serde_json::Map::new();
            for field in ["partId", "mimeType", "filename", "headers", "body"] {
                if let Some(value) = part.get(field) {
                    leaf.insert(field.into(), value.clone());
                }
            }
            out.push(Value::Object(leaf));
            return Ok(());
        }
        if let Some(parts) = part["parts"].as_array() {
            for part in parts {
                calendars(part, depth + 1, left, out)?;
            }
        }
        Ok(())
    }
    let mut parts = Vec::new();
    calendars(&resource["payload"], 0, &mut 4096, &mut parts)?;
    let mut hash = Sha256::new();
    hash.update(source.as_bytes());
    hash.update(serde_json::to_vec(inline.as_ref()).map_err(|_| "invalid_message")?);
    Ok(Prepared {
        source_hash: hash.finalize().into(),
        fallback: None,
        inline,
        source,
        base: json!({"id":id,"threadId":resource["threadId"],"labelIds":resource["labelIds"],"hasHtml":has_html,"payload":{"mimeType":"multipart/mixed","headers":resource["payload"]["headers"],"parts":parts},"nativeSummary":prepared["summary"],"nativeContent":prepared}),
    })
}

#[cfg(test)]
fn prepare_for_store(
    resource: Arc<Value>,
    id: &str,
    now: i64,
    inline: Arc<Value>,
) -> Result<Prepared, &'static str> {
    prepare_for_store_bounded(resource, id, now, MAX_BYTES, inline)
}
/// The invitation an earlier read of the message cached, for the reader.
fn cached_invite(result: &mut Value, account: &str, id: &str) {
    if let Ok(body) = cache::call("cache.bodyRead", &json!({"accountId":account,"id":id}))
        && body["invite"].is_object()
    {
        result["cachedInvite"] = body["invite"].clone();
    }
}
#[cfg(test)]
fn prepare_for_store_bounded(
    resource: Arc<Value>,
    id: &str,
    now: i64,
    limit: usize,
    inline: Arc<Value>,
) -> Result<Prepared, &'static str> {
    let size = serde_json::to_vec(resource.as_ref())
        .map_err(|_| "invalid_message")?
        .len();
    prepare_for_store_sized(resource, id, now, limit, inline, size)
}
/// `prepare_for_store_bounded` for a resource whose serialized size the
/// caller already measured.
fn prepare_for_store_sized(
    resource: Arc<Value>,
    id: &str,
    now: i64,
    limit: usize,
    inline: Arc<Value>,
    size: usize,
) -> Result<Prepared, &'static str> {
    // Preserve the existing accepted resource limit. A pathological charset
    // expansion can make prepared text larger than its original resource; keep
    // that rare entry in its old bounded form instead of rejecting valid mail.
    if size > limit {
        return Err("reader_resource_too_large");
    }
    let prepared = prepare(resource.as_ref(), id, now, inline.clone())?;
    if prepared.bytes()? <= limit {
        return Ok(prepared);
    }
    Ok(Prepared {
        source: String::new(),
        base: Value::Null,
        source_hash: [0; 32],
        fallback: Some((resource, now)),
        inline,
    })
}

fn render_prepared(
    prepared: &Prepared,
    account: &str,
    id: &str,
    key: &str,
    mut options: Value,
    renders: &Arc<Mutex<cache::render::RenderCache>>,
    live: Option<&Arc<Mutex<bool>>>,
) -> Result<Value, &'static str> {
    if let Some((resource, now)) = &prepared.fallback {
        return render_prepared(
            &prepare(resource.as_ref(), id, *now, prepared.inline.clone())?,
            account,
            id,
            key,
            options,
            renders,
            live,
        );
    }
    let html_body = prepared.base["nativeContent"]["body"]["source"] == "html";
    options["withPlainText"] = json!(html_body);
    options["withReader"] = json!(true);
    let mut revision = Sha256::new();
    revision.update(prepared.source_hash);
    revision.update(serde_json::to_vec(&options).map_err(|_| "invalid_params")?);
    let revision = format!("{:x}", revision.finalize());
    // After the revision, which `source_hash` already binds to these pictures,
    // and only from the prepared message: a caller cannot name its own.
    options["inlineImageData"] = if prepared.inline.is_object() {
        prepared.inline.as_ref().clone()
    } else {
        json!({})
    };
    let mut rendered = super::content::render(
        &json!({"accountId":account,"messageId":id,"html":prepared.source,"options":options}),
        renders,
        live,
    )?;
    // QML draws both sanitized document trees. Serialized HTML copies are
    // redundant and must not cross the process boundary a second time.
    rendered
        .as_object_mut()
        .ok_or("invalid_message")?
        .remove("html");
    if let Some(reader) = rendered["reader"].as_object_mut() {
        reader.remove("html");
    }
    rendered["revision"] = json!(revision);
    let mut result = prepared.base.clone();
    if html_body && rendered["plainText"].is_object() {
        result["nativeContent"]["body"] = json!({"text":rendered["plainText"]["text"],"source":"html","bodyDirection":rendered["plainText"]["bodyDirection"]});
    }
    result["readerKey"] = json!(key);
    result["nativeRender"] = rendered;
    Ok(result)
}

/// Why an IMAP read returned no message. A folder fetch that failed is reported
/// only as `warning`; returning that code lets diagnostics name the real failure
/// instead of `reader_message_missing`.
fn missing_reason(warning: &Value) -> &'static str {
    const KNOWN: &[&str] = &[
        "too_many_mime_parts",
        "invalid_message",
        "invalid_message_header",
        "imap_response_too_complex",
        "imap_invalid_response",
        "imap_message_expired",
        "imap_command_failed",
        "mail_response_too_large",
        "mail_network_failed",
        "mail_connection_closed",
        "worker_failed",
    ];
    warning
        .as_str()
        .and_then(|warning| KNOWN.iter().copied().find(|known| *known == warning))
        .unwrap_or("reader_message_missing")
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn projection(
    resource: &Value,
    account: &str,
    id: &str,
    key: &str,
    now: i64,
    options: Value,
    renders: &Arc<Mutex<cache::render::RenderCache>>,
    live: Option<&Arc<Mutex<bool>>>,
) -> Result<Value, &'static str> {
    render_prepared(
        &prepare(resource, id, now, Default::default())?,
        account,
        id,
        key,
        options,
        renders,
        live,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn a_failed_fetch_is_reported_instead_of_a_missing_message() {
        assert_eq!(
            missing_reason(&json!("mail_network_failed")),
            "mail_network_failed"
        );
        assert_eq!(missing_reason(&json!(null)), "reader_message_missing");
        assert_eq!(
            missing_reason(&json!("not_an_error_id")),
            "reader_message_missing"
        );
    }

    fn fixture() -> Value {
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
            "<p>Hello</p><script>EVIL_SCRIPT</script><img src=\"https://example.org/pixel\">",
        );
        json!({"id":"m","payload":{"mimeType":"multipart/mixed","headers":[{"name":"Subject","value":"Hello"}],"parts":[
            {"mimeType":"text/html","body":{"data":encoded}},
            {"mimeType":"application/octet-stream","filename":"file.bin","body":{"data":"RklMRV9TRUNSRVQ","attachmentId":"attachment"}},
            {"mimeType":"text/calendar","body":{"data":"QkVHSU46VkNBTEVOREFS"},"parts":[{"mimeType":"application/octet-stream","body":{"data":"NESTED_SECRET"}}]}
        ]}})
    }
    #[test]
    fn projection_keeps_display_and_locators_without_sender_html_or_files() {
        let result = projection(
            &fixture(),
            "a@example.org",
            "m",
            "1",
            0,
            json!({}),
            &Default::default(),
            None,
        )
        .unwrap();
        assert!(result["nativeContent"].get("html").is_none());
        let text = result.to_string();
        assert!(!text.contains("RklMRV9TRUNSRVQ"));
        assert!(!text.contains("NESTED_SECRET"));
        assert!(!text.contains("EVIL_SCRIPT"));
        assert_eq!(result["readerKey"], "1");
        assert_eq!(
            result["payload"]["parts"][0]["body"]["data"],
            "QkVHSU46VkNBTEVOREFS"
        );
        assert!(result["nativeRender"]["document"].is_object());
    }
    #[test]
    fn opaque_sources_are_bound_to_account_and_message() {
        let mut store = ReaderStore::default();
        let key = store
            .put_now(
                "a",
                "m",
                Arc::new(prepare(&fixture(), "m", 0, Default::default()).unwrap()),
                None,
            )
            .unwrap();
        assert!(store.get("b", "m", &key).is_err());
        assert!(store.get("a", "other", &key).is_err());
        assert!(store.get("a", "m", &key).is_ok());
    }
    #[test]
    fn dropped_request_invalidates_workers_and_clears_registration() {
        let store = Arc::new(Mutex::new(ReaderStore::default()));
        let job = Job {
            live: Arc::new(Mutex::new(true)),
            cancelled: Arc::new(Notify::new()),
        };
        let key = ("a".into(), "request".into());
        store.lock().unwrap().jobs.insert(key.clone(), job.clone());
        drop(Registration {
            store: store.clone(),
            key,
            live: job.live.clone(),
        });
        assert_eq!(job.current(), Err("reader_cancelled"));
        assert!(store.lock().unwrap().jobs.is_empty());
        assert!(
            projection(
                &fixture(),
                "a",
                "m",
                "1",
                0,
                json!({}),
                &Default::default(),
                Some(&job.live)
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn cancel_before_open_refuses_before_registry_or_provider_read() {
        let session = Session::default();
        session
            .reader_call(
                "reader.cancel",
                &json!({"accountId":"synthetic@example.org","requestId":"early"}),
            )
            .await
            .unwrap();
        let result = session.reader_call("reader.open", &json!({"accountId":"synthetic@example.org","id":"m","requestId":"early","cacheOnly":false,"now":0,"options":{}})).await;
        assert_eq!(result, Err("reader_cancelled"));
        assert!(session.reader.lock().unwrap().jobs.is_empty());
    }
    #[test]
    fn cancelled_render_cannot_commit_to_shared_cache() {
        let cache = Arc::new(Mutex::new(cache::render::RenderCache::default()));
        let live = Arc::new(Mutex::new(false));
        let params = json!({"accountId":"a","messageId":"m","html":"<p>hello</p>","options":{}});
        assert_eq!(
            super::super::content::render(&params, &cache, Some(&live)),
            Err("reader_cancelled")
        );
        assert!(
            cache
                .lock()
                .unwrap()
                .get("a", "m", "<p>hello</p>", &json!({"options":{}}))
                .is_none()
        );
    }
    #[test]
    fn deferred_html_read_matches_rendered_body_and_preserves_summary() {
        let resource = fixture();
        let original = message::content::prepare(&resource, 0).unwrap();
        let deferred = message::content::prepare_for_render(&resource, 0).unwrap();
        assert_eq!(original["summary"], deferred["summary"]);
        assert_eq!(original["attachments"], deferred["attachments"]);
        assert_eq!(deferred["body"]["text"], "");
        let rendered = projection(
            &resource,
            "a",
            "m",
            "k",
            0,
            json!({}),
            &Default::default(),
            None,
        )
        .unwrap();
        assert_eq!(
            rendered["nativeContent"]["body"]["text"],
            rendered["nativeRender"]["plainText"]["text"]
        );
        assert_eq!(
            rendered["nativeContent"]["body"]["bodyDirection"],
            rendered["nativeRender"]["plainText"]["bodyDirection"]
        );
        assert_eq!(rendered["nativeSummary"], original["summary"]);
        let plain = json!({"id":"m","payload":{"mimeType":"text/plain","headers":[],"body":{"data":"SGVsbG8"}}});
        assert_eq!(
            message::content::prepare(&plain, 0).unwrap(),
            message::content::prepare_for_render(&plain, 0).unwrap()
        );
    }
    #[test]
    fn compact_render_preserves_both_documents_and_every_policy_field() {
        let prepared = prepare(&fixture(), "m", 0, Default::default()).unwrap();
        let options = json!({"withPlainText":true,"withReader":true});
        let mut old = super::super::content::render(
            &json!({"accountId":"a","messageId":"m","html":prepared.source,"options":options}),
            &Default::default(),
            None,
        )
        .unwrap();
        old.as_object_mut().unwrap().remove("html");
        old["reader"].as_object_mut().unwrap().remove("html");
        let mut current = render_prepared(
            &prepared,
            "a",
            "m",
            "key",
            options,
            &Default::default(),
            None,
        )
        .unwrap()["nativeRender"]
            .take();
        assert!(current.get("html").is_none());
        assert!(current["reader"].get("html").is_none());
        current.as_object_mut().unwrap().remove("revision");
        assert_eq!(old, current);
    }
    #[test]
    fn prepared_cache_discards_file_octets_and_reuses_prepared_identity() {
        let mut resource = fixture();
        resource["payload"]["parts"][1]["body"]["data"] = json!("A".repeat(2 * 1024 * 1024));
        let prepared =
            Arc::new(prepare_for_store(Arc::new(resource), "m", 0, Default::default()).unwrap());
        assert!(prepared.fallback.is_none());
        assert!(prepared.bytes().unwrap() < 10000);
        let mut store = ReaderStore::default();
        let key = store.put_now("a", "m", prepared.clone(), None).unwrap();
        assert!(Arc::ptr_eq(
            &prepared,
            &store.get("a", "m", &key).unwrap().0
        ));
    }
    #[test]
    fn a_reopen_reuses_the_prepared_message_until_its_account_is_cleared() {
        let prepared =
            Arc::new(prepare_for_store(Arc::new(fixture()), "m", 0, Default::default()).unwrap());
        let mut store = ReaderStore::default();
        let live = Some(Instant::now());
        let first = store
            .put_now("imap:a@example.org", "1.7:INBOX", prepared.clone(), live)
            .unwrap();
        let second = store
            .put_now("imap:a@example.org", "1.7:INBOX", prepared.clone(), live)
            .unwrap();
        // The newest entry answers, under its own key, without a read.
        let (found, key, _) = store.reusable("imap:a@example.org", "1.7:INBOX").unwrap();
        assert!(Arc::ptr_eq(&found, &prepared));
        assert_eq!(key, second);
        assert_ne!(key, first);
        assert!(store.reusable("imap:a@example.org", "1.8:INBOX").is_none());
        assert!(store.reusable("imap:b@example.org", "1.7:INBOX").is_none());
        store
            .put_now("imap:b@example.org", "1.7:INBOX", prepared.clone(), live)
            .unwrap();
        store.forget("IMAP:A@example.org");
        assert!(store.reusable("imap:a@example.org", "1.7:INBOX").is_none());
        assert!(
            store
                .get("imap:a@example.org", "1.7:INBOX", &second)
                .is_err()
        );
        assert!(store.reusable("imap:b@example.org", "1.7:INBOX").is_some());
        assert_eq!(store.bytes, prepared.bytes().unwrap());
        // An old entry is read again from the provider.
        store.entries[0].fetched = Some(Instant::now() - REUSE_FOR);
        assert!(store.reusable("imap:b@example.org", "1.7:INBOX").is_none());
    }
    #[test]
    fn a_copy_prepared_from_the_disk_cache_never_stands_in_for_a_live_read() {
        let prepared =
            Arc::new(prepare_for_store(Arc::new(fixture()), "m", 0, Default::default()).unwrap());
        let mut store = ReaderStore::default();
        // A cache-only open (the instant paint) prepares the disk copy...
        let cached = store
            .put_now("gmail:a@example.org", "m", prepared.clone(), None)
            .unwrap();
        // ...which renders under its key, but the live open that follows
        // still reads the provider.
        assert!(store.get("gmail:a@example.org", "m", &cached).is_ok());
        assert!(store.reusable("gmail:a@example.org", "m").is_none());
        // Once the live read is prepared, a reopen reuses that one alone.
        let live = store
            .put_now(
                "gmail:a@example.org",
                "m",
                prepared.clone(),
                Some(Instant::now()),
            )
            .unwrap();
        store
            .put_now("gmail:a@example.org", "m", prepared.clone(), None)
            .unwrap();
        assert_eq!(store.reusable("gmail:a@example.org", "m").unwrap().1, live);
    }
    #[tokio::test]
    async fn signing_out_or_rebinding_drops_the_accounts_prepared_messages() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("omamail-reader-forget-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let session = Session {
            queries: Arc::new(crate::cache::query::QueryCache::at(root.clone())),
            ..Default::default()
        };
        let prepared =
            Arc::new(prepare_for_store(Arc::new(fixture()), "m", 0, Default::default()).unwrap());
        let (one, two) = ("imap:one@example.org", "imap:two@example.org");
        let fill = |account: &str| {
            session
                .reader
                .lock()
                .unwrap()
                .put_now(account, "m", prepared.clone(), Some(Instant::now()))
                .unwrap();
        };
        let held = |account: &str| {
            session
                .reader
                .lock()
                .unwrap()
                .reusable(account, "m")
                .is_some()
        };
        fill(one);
        fill(two);
        let job = Job {
            live: Arc::new(Mutex::new(true)),
            cancelled: Arc::new(Notify::new()),
        };
        session
            .reader
            .lock()
            .unwrap()
            .jobs
            .insert((one.into(), "r1".into()), job.clone());
        let generation = session
            .dispatch("cache.queryRestore", &json!({ "accountId": one }))
            .await
            .unwrap()["generation"]
            .clone();
        let bind = |email: &str| json!({"accountId":one,"generation":generation,"email":email});
        // Binding (and binding again, on a switch) to the same mailbox keeps them.
        for email in ["a@example.org", "A@example.org"] {
            let bound = session
                .dispatch("cache.queryBind", &bind(email))
                .await
                .unwrap();
            assert_eq!(bound["rebound"], false);
            assert!(held(one));
        }
        assert!(job.current().is_ok());
        // Another mailbox behind the account: its copies and reads go.
        let bound = session
            .dispatch("cache.queryBind", &bind("b@example.org"))
            .await
            .unwrap();
        assert_eq!(bound["rebound"], true);
        assert!(!held(one));
        assert_eq!(job.current(), Err("reader_cancelled"));
        assert!(held(two));
        // Signing out (or removing the account) clears them too.
        fill(one);
        session
            .dispatch(
                "cache.queryClear",
                &json!({"accountId":one,"generation":generation}),
            )
            .await
            .unwrap();
        assert!(!held(one));
        assert!(held(two));
        session.queries.shutdown().await.unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn signing_out_stops_and_deletes_the_accounts_kept_mail() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("omamail-reader-offline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("cache")).unwrap();
        let account = "imap:kept@example.org";
        let offline = crate::sync::offline::OfflineSync::with(
            Some(crate::cache::offline::Root::new(root.join("state"))),
            Arc::new(|_: String| -> futures_util::future::BoxFuture<'static, Result<Value, &'static str>> {
                Box::pin(async { Err("auth_signed_out") })
            }),
            Arc::new(move || Ok(vec![(account.to_owned(), "imap".to_owned())])),
            Default::default(),
        );
        let session = Session {
            queries: Arc::new(crate::cache::query::QueryCache::at(root.join("cache"))),
            offline,
            ..Default::default()
        };
        session
            .dispatch(
                "offline.environment",
                &json!({"online":false,"metered":false}),
            )
            .await
            .unwrap();
        let configured = session
            .dispatch(
                "offline.configure",
                &json!({"accountId":account,"enabled":true}),
            )
            .await
            .unwrap();
        assert_eq!(configured["enabled"], true);
        let store = root
            .join("state/omamail/offline")
            .join(crate::cache::offline::account_directory(account));
        assert!(store.join("mail.sqlite3").exists());
        let generation = session
            .dispatch("cache.queryRestore", &json!({ "accountId": account }))
            .await
            .unwrap()["generation"]
            .clone();
        session
            .dispatch(
                "cache.queryClear",
                &json!({"accountId":account,"generation":generation}),
            )
            .await
            .unwrap();
        assert!(!store.exists());
        let status = session
            .dispatch("offline.status", &json!({ "accountId": account }))
            .await
            .unwrap();
        assert_eq!(status["accounts"][0]["enabled"], false);
        assert_eq!(status["accounts"][0]["state"], "disabled");
        session.offline.shutdown().await;
        session.queries.shutdown().await.unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn the_latest_fetch_is_reused_however_recently_an_older_one_was_rendered() {
        let prepared =
            Arc::new(prepare_for_store(Arc::new(fixture()), "m", 0, Default::default()).unwrap());
        let mut store = ReaderStore::default();
        let account = "imap:fresh@example.org";
        let earlier = Instant::now() - Duration::from_secs(60);
        let old = store
            .put_now(account, "m", prepared.clone(), Some(earlier))
            .unwrap();
        let new = store
            .put_now(account, "m", prepared.clone(), Some(Instant::now()))
            .unwrap();
        // Rendering the older key moves it to the back of the queue...
        store.get(account, "m", &old).unwrap();
        // ...but a reopen still takes the newer fetch.
        assert_eq!(store.reusable(account, "m").unwrap().1, new);
    }
    #[tokio::test]
    async fn nothing_read_before_an_accounts_caches_were_cleared_is_stored_or_served() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("omamail-reader-generation-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let queries = crate::cache::query::QueryCache::at(root.clone());
        let account = "imap:generation@example.org";
        let prepared =
            Arc::new(prepare_for_store(Arc::new(fixture()), "m", 0, Default::default()).unwrap());
        let mut store = ReaderStore::default();
        let before = cache::generation(account);
        let key = store
            .put(account, "m", prepared.clone(), Some(Instant::now()), before)
            .unwrap();
        // An open (or preload) reads under `before`; the account is cleared.
        queries.clear_messages(account).await.unwrap();
        assert_ne!(cache::generation(account), before);
        // What it prepared is refused, in memory and on disk...
        assert_eq!(
            store.put(account, "m", prepared.clone(), Some(Instant::now()), before),
            Err("reader_cancelled")
        );
        assert_eq!(
            cache::resource::put_guarded(
                account,
                "m",
                &fixture(),
                Arc::new(Mutex::new(true)),
                before
            )
            .await,
            Err("cache_stale_generation")
        );
        // ...and nothing prepared before is served by a render or a reopen.
        assert_eq!(
            store.get(account, "m", &key).err(),
            Some("reader_source_expired")
        );
        assert!(store.reusable(account, "m").is_none());
        // A render that finished after the clear is not shown, nor kept.
        let renders: Arc<Mutex<cache::render::RenderCache>> = Default::default();
        renders
            .lock()
            .unwrap()
            .put(account, "m", "html", &json!({}), json!({"html":"old"}))
            .unwrap();
        assert_eq!(
            current_generation(account, before, &renders),
            Err("reader_cancelled")
        );
        assert!(
            renders
                .lock()
                .unwrap()
                .get(account, "m", "html", &json!({}))
                .is_none()
        );
        assert!(current_generation(account, cache::generation(account), &renders).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn clearing_an_account_cancels_its_reads_in_flight() {
        let mut store = ReaderStore::default();
        let job = |live: bool| Job {
            live: Arc::new(Mutex::new(live)),
            cancelled: Arc::new(Notify::new()),
        };
        let (mine, other) = (job(true), job(true));
        store
            .jobs
            .insert(("imap:a@example.org".into(), "r1".into()), mine.clone());
        store
            .jobs
            .insert(("imap:b@example.org".into(), "r2".into()), other.clone());
        store.forget("imap:A@example.org");
        // The read in flight can neither store what it read nor render it.
        assert_eq!(mine.current(), Err("reader_cancelled"));
        assert!(!*mine.live.lock().unwrap());
        assert!(other.current().is_ok());
    }
    #[test]
    fn the_disk_cache_keeps_attachments_as_locators_only() {
        let picture = "A".repeat(1000);
        let resource = json!({"id":"m","payload":{"mimeType":"multipart/mixed","headers":[],"parts":[
            {"mimeType":"text/plain","body":{"data":"aGk"}},
            {"mimeType":"application/pdf","filename":"a.pdf","body":{"size":9,"data":"RklMRQ","attachmentId":"part:2"}},
            {"mimeType":"image/png","filename":"small.png","body":{"size":750,"data":picture,"attachmentId":"part:3"}},
            {"mimeType":"image/jpeg","filename":"big.jpg","body":{"size":6000000,"data":"A".repeat(8_000_000),"attachmentId":"part:4"}},
            {"mimeType":"image/png","headers":[{"name":"Content-ID","value":"<logo>"}],"body":{"data":"iVBO"}}
        ]}});
        let kept = message::content::compact_for_cache(&resource);
        let parts = &kept["payload"]["parts"];
        assert_eq!(parts[0]["body"]["data"], "aGk", "text stays");
        assert!(
            parts[1]["body"].get("data").is_none(),
            "a file is a locator"
        );
        assert_eq!(parts[1]["body"]["attachmentId"], "part:2");
        assert_eq!(parts[1]["body"]["size"], 9);
        assert_eq!(
            parts[2]["body"]["data"],
            json!(picture),
            "a thumbnail-sized picture stays"
        );
        assert!(
            parts[3]["body"].get("data").is_none(),
            "a large picture is a locator"
        );
        assert_eq!(
            parts[4]["body"]["data"], "iVBO",
            "the HTML's own picture stays"
        );
        assert!(serde_json::to_vec(&kept).unwrap().len() < 4096);
        // What the reader shows from the cache is unchanged.
        assert_eq!(
            message::content::prepare(&kept, 0).unwrap()["attachments"],
            message::content::prepare(&resource, 0).unwrap()["attachments"]
        );
    }
    #[test]
    fn prepared_expansion_keeps_old_resource_bound_and_render_parity() {
        let resource = Arc::new(
            json!({"id":"m","payload":{"mimeType":"text/plain","headers":[],"body":{"data":"SGVsbG8"}}}),
        );
        let old_bytes = serde_json::to_vec(resource.as_ref()).unwrap().len();
        let prepared =
            prepare_for_store_bounded(resource.clone(), "m", 0, old_bytes, Default::default())
                .unwrap();
        assert!(prepared.fallback.is_some());
        assert_eq!(prepared.bytes().unwrap(), old_bytes);
        let rendered = render_prepared(
            &prepared,
            "a",
            "m",
            "k",
            json!({}),
            &Default::default(),
            None,
        )
        .unwrap();
        assert_eq!(
            rendered,
            projection(
                resource.as_ref(),
                "a",
                "m",
                "k",
                0,
                json!({}),
                &Default::default(),
                None
            )
            .unwrap()
        );
        assert!(
            prepare_for_store_bounded(resource, "m", 0, old_bytes - 1, Default::default()).is_err()
        );
    }
    #[test]
    fn revision_tracks_every_render_policy_and_source_without_instance_keys() {
        let prepared = prepare(&fixture(), "m", 0, Default::default()).unwrap();
        let render = |p: &Prepared, key: &str, options: Value| {
            render_prepared(p,"a","m",key,options,&Default::default(),None).unwrap()["nativeRender"]["revision"].clone()
        };
        let first = render(&prepared, "first", json!({}));
        assert_eq!(first, render(&prepared, "second", json!({})));
        assert_ne!(
            first,
            render(&prepared, "first", json!({"allowRemoteImages":true}))
        );
        assert_ne!(
            first,
            render(&prepared, "first", json!({"keepColors":true}))
        );
        let mut resource = fixture();
        resource["payload"]["parts"][0]["body"]["data"] =
            json!(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("<p>Different</p>"));
        assert_ne!(
            first,
            render(
                &prepare(&resource, "m", 0, Default::default()).unwrap(),
                "first",
                json!({})
            )
        );
    }

    // A message's pasted screenshots and signature logos are `cid:` parts. The
    // reader draws them as checked data in every view; Qt has no `cid:` scheme,
    // so an unresolved reference, a part that is not a picture, or a map the
    // caller supplies must never reach it as a source.
    #[tokio::test]
    async fn embedded_parts_resolve_cid_sources_and_nothing_else_does() {
        let mut png = Vec::new();
        image::RgbaImage::new(2, 2)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let encode = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
        let html = "<p>Before</p><img src=\"cid:Logo%40Example\" alt=\"logo\">\
            <img src=\"cid:missing@example\" alt=\"gone\"><img src=\"cid:fake@example\" alt=\"fake\">";
        let part = |id: &str, data: &[u8]| {
            json!({"mimeType":"image/png","filename":"x.png","headers":[
                {"name":"Content-ID","value":format!("<{id}>")},
                {"name":"Content-Disposition","value":"inline"}],
                "body":{"attachmentId":"part","size":data.len(),"data":encode(data)}})
        };
        let resource = json!({"id":"m","payload":{"mimeType":"multipart/related","headers":[],"parts":[
            {"mimeType":"text/html","body":{"data":encode(html.as_bytes())}},
            part("logo@example", &png),
            part("fake@example", b"not a picture")
        ]}});
        let inline = inline_image_data(Arc::new(resource.clone())).await;
        assert_eq!(
            inline.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["logo@example"]
        );
        let prepared = prepare(&resource, "m", 0, Arc::new(inline)).unwrap();
        let forged = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&png)
        );
        let result = render_prepared(
            &prepared,
            "a",
            "m",
            "k",
            json!({"inlineImageData":{"missing@example":forged}}),
            &Default::default(),
            None,
        )
        .unwrap();
        let rendered = &result["nativeRender"];
        for document in [&rendered["document"], &rendered["reader"]["document"]] {
            let text = document.to_string();
            assert_eq!(text.matches("data:image/png;base64,").count(), 1, "{text}");
            assert!(!text.contains("cid:"), "{text}");
        }
        assert!(rendered["reader"]["document"].to_string().contains("gone"));
        assert!(
            rendered["plainText"]["images"][0]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
    }

    // The pictures a message's HTML names are kept up to 8 MiB in all, so the
    // three views still fit one reader response: a message carrying more opens
    // with the ones that fit, and a part no `cid:` reference names is never
    // prepared at all.
    #[tokio::test]
    async fn embedded_pictures_past_the_budget_are_dropped_and_unnamed_parts_ignored() {
        let noise = |seed: u32| {
            let mut state = seed;
            let picture = image::RgbImage::from_fn(1300, 1000, |_, _| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let [a, b, c, _] = state.to_le_bytes();
                image::Rgb([a, b, c])
            });
            let mut png = Vec::new();
            picture
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            png
        };
        let mut small = Vec::new();
        image::RgbaImage::new(2, 2)
            .write_to(
                &mut std::io::Cursor::new(&mut small),
                image::ImageFormat::Png,
            )
            .unwrap();
        let first = noise(1);
        let second = noise(2);
        // Each is more than half the budget once it is a data URI.
        assert!(first.len() * 4 / 3 > 4 * 1024 * 1024 && second.len() * 4 / 3 > 4 * 1024 * 1024);
        let encode = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
        let part = |id: &str, data: &[u8]| {
            json!({"mimeType":"image/png","headers":[
                {"name":"Content-ID","value":format!("<{id}>")},
                {"name":"Content-Disposition","value":"inline"}],
                "body":{"data":encode(data)}})
        };
        let html = "<img src=\"cid:first@example\"><img src=\"cid:second@example\"><img src=\"cid:small@example\">";
        let resource = json!({"id":"m","payload":{"mimeType":"multipart/related","headers":[],"parts":[
            {"mimeType":"text/html","body":{"data":encode(html.as_bytes())}},
            part("first@example", &first),
            part("second@example", &second),
            part("small@example", &small),
            part("unnamed@example", &small)
        ]}});
        let inline = inline_image_data(Arc::new(resource.clone())).await;
        let mut kept = inline
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        kept.sort();
        assert_eq!(kept, ["first@example", "small@example"]);
        assert!(inline_bytes(&inline) <= 8 * 1024 * 1024);
        let prepared = prepare(&resource, "m", 0, Arc::new(inline)).unwrap();
        let result = render_prepared(
            &prepared,
            "a",
            "m",
            "k",
            json!({"withReader":true}),
            &Default::default(),
            None,
        )
        .unwrap();
        let text = result["nativeRender"]["document"].to_string();
        assert_eq!(
            text.matches("data:image/png;base64,").count(),
            2,
            "the two that fit are drawn"
        );
        assert!(!text.contains("cid:"));
    }

    // The viewer draws an attachment only as the backend prepared it: a real
    // picture comes back as checked raster data, anything else is refused, and
    // the bytes are found in the downloaded message by the part's locator.
    #[tokio::test]
    async fn attachment_pictures_are_prepared_or_refused() {
        let mut png = Vec::new();
        image::RgbaImage::new(3, 2)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&png);
        let prepared = attachment_image(&json!({"data":encoded})).await.unwrap();
        assert!(message::html::is_raster_data_image(
            prepared["data"].as_str().unwrap()
        ));
        assert_eq!(
            attachment_image(&json!({"data":"PHN2Zz48L3N2Zz4"})).await,
            Err("public_image_refused"),
            "an SVG is not a picture this draws"
        );
        assert_eq!(
            attachment_image(&json!({"data":encoded,"open":true})).await,
            Err("invalid_params")
        );
        let resource = json!({"payload":{"parts":[
            {"mimeType":"text/plain","body":{"data":"aGk"}},
            {"mimeType":"image/png","filename":"a.png","body":{"attachmentId":"part:2","data":encoded}},
            {"mimeType":"image/png","filename":"b.png","body":{"attachmentId":"part:3"}}
        ]}});
        assert_eq!(
            message::content::attachment_bytes(&resource, "part:2"),
            Some(png)
        );
        assert_eq!(
            message::content::attachment_bytes(&resource, "part:3"),
            None
        );
        assert_eq!(message::content::attachment_bytes(&resource, ""), None);
    }
}
