//! "Keep mail on this computer": the per-account coordinator that downloads
//! every folder into the retained store (`cache::offline`), keeps it in step
//! with the server, and answers the `offline.*` methods.
//!
//! Each enabled account has one worker task with one background connection.
//! Every write to an account's store happens under that account's gate and
//! only while the run that wants it has not been stopped; removing an account
//! stops the run, withdraws its binding epoch from the registry, then deletes
//! the files under the same gate, so nothing read before a removal is stored
//! after it, in this process or after a restart.
mod inventory;
mod progress;
mod scheduler;
#[cfg(test)]
mod tests;
mod worker;

use crate::cache::offline::{Filter, Root, Settings, Store};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::future::BoxFuture;
use progress::{State, Status};
use scheduler::{Environment, Stop};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{Notify, broadcast, watch},
    task::JoinHandle,
};

type Result<T> = std::result::Result<T, &'static str>;
/// Resolves an account's connection parameters (settings and credential).
pub(crate) type Resolve = Arc<dyn Fn(String) -> BoxFuture<'static, Result<Value>> + Send + Sync>;
/// The registered accounts, as (id, provider).
pub(crate) type Directory = Arc<dyn Fn() -> Result<Vec<(String, String)>> + Send + Sync>;

/// Providers whose mail can be kept: IMAP-based accounts in phase 1.
fn supported(provider: &str) -> bool {
    matches!(provider, "imap" | "outlook")
}

/// How often the worker looks for new, moved and deleted mail once a pass is
/// complete, and how it backs off after failures.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Timing {
    pub(crate) reconcile: Duration,
    pub(crate) backoff: Duration,
    pub(crate) max_backoff: Duration,
    pub(crate) recheck: Duration,
    /// The free space the filesystem must keep.
    pub(crate) reserve: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            reconcile: Duration::from_secs(10 * 60),
            backoff: Duration::from_secs(30),
            max_backoff: Duration::from_secs(30 * 60),
            recheck: Duration::from_secs(60),
            reserve: 1024 * 1024 * 1024,
        }
    }
}

pub(crate) struct Account {
    id: String,
    /// The account's gate: the open store, if any. Every read and write of
    /// the account's retained mail holds it.
    store: Mutex<Option<Store>>,
    status: Mutex<Status>,
    run: Mutex<Option<Run>>,
    wake: Notify,
    emitted: Mutex<Option<Instant>>,
}

struct Run {
    stop: Arc<Stop>,
    handle: JoinHandle<()>,
}

pub(crate) struct Inner {
    root: Option<Root>,
    registry: Mutex<Option<BTreeMap<String, Settings>>>,
    accounts: Mutex<HashMap<String, Arc<Account>>>,
    environment: watch::Sender<Environment>,
    events: broadcast::Sender<Value>,
    sequence: AtomicU64,
    resolve: Resolve,
    directory: Directory,
    timing: Timing,
    started: AtomicBool,
    closed: AtomicBool,
}

/// The `Session`'s owner of retained mail.
pub struct OfflineSync {
    inner: Arc<Inner>,
}

impl Default for OfflineSync {
    fn default() -> Self {
        // Tests never touch the user's state directory by default.
        #[cfg(test)]
        let root = None;
        #[cfg(not(test))]
        let root = crate::platform::dirs::AppDirs::discover()
            .ok()
            .map(|dirs| Root::new(dirs.state));
        Self::with(
            root,
            Arc::new(|account| {
                Box::pin(async move { crate::providers::imap::offline::resolve(&account).await })
            }),
            Arc::new(registered),
            Timing::default(),
        )
    }
}

fn registered() -> Result<Vec<(String, String)>> {
    let list = crate::account::list_readonly()?;
    Ok(list["accounts"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    Some((
                        row["id"].as_str()?.to_lowercase(),
                        row["provider"].as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn account_param(params: &Value) -> Result<String> {
    params["accountId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
        .map(str::to_lowercase)
        .ok_or("invalid_params")
}

fn only_keys(params: &Value, allowed: &[&str]) -> Result<()> {
    let fields = params.as_object().ok_or("invalid_params")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("invalid_params");
    }
    Ok(())
}

impl OfflineSync {
    pub(crate) fn with(
        root: Option<Root>,
        resolve: Resolve,
        directory: Directory,
        timing: Timing,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                root,
                registry: Mutex::new(None),
                accounts: Mutex::new(HashMap::new()),
                environment: watch::channel(Environment::default()).0,
                events: broadcast::channel(256).0,
                sequence: AtomicU64::new(0),
                resolve,
                directory,
                timing,
                started: AtomicBool::new(false),
                closed: AtomicBool::new(false),
            }),
        }
    }

    /// `offline.progress` notifications.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.inner.events.subscribe()
    }

    /// Resumes every enabled account's downloads, once per process, and
    /// deletes stores no registry entry names. Cheap after the first call.
    pub(crate) fn start(&self) {
        if self.inner.root.is_none()
            || self.inner.closed.load(Ordering::SeqCst)
            || self.inner.started.swap(true, Ordering::SeqCst)
        {
            return;
        }
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let loaded = {
                let inner = inner.clone();
                tokio::task::spawn_blocking(move || -> Result<Vec<String>> {
                    let root = inner.root.as_ref().ok_or("offline_unavailable")?;
                    // Under the registry lock: an account enabled meanwhile
                    // is either in this snapshot or created after the sweep.
                    let mut registry = inner.registry.lock().map_err(|_| "offline_store_failed")?;
                    if registry.is_none() {
                        *registry = Some(root.load()?);
                    }
                    let settings = registry.clone().unwrap_or_default();
                    let current: Vec<String> = settings
                        .keys()
                        .map(|a| crate::cache::offline::account_directory(a))
                        .collect();
                    for name in root.directories()? {
                        if !current.contains(&name) {
                            let _ = root.remove_directory(&name);
                        }
                    }
                    drop(registry);
                    Ok(settings
                        .into_iter()
                        .filter(|(_, s)| s.enabled)
                        .map(|(a, _)| a)
                        .collect())
                })
                .await
            };
            if let Ok(Ok(enabled)) = loaded {
                for account in enabled {
                    inner.launch(&account);
                }
            }
        });
    }

    /// Stops every worker; called before provider sessions shut down.
    pub(crate) async fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        let runs: Vec<Run> = {
            let accounts = self
                .inner
                .accounts
                .lock()
                .map(|a| a.values().cloned().collect::<Vec<_>>());
            accounts
                .unwrap_or_default()
                .into_iter()
                .filter_map(|account| account.run.lock().ok().and_then(|mut r| r.take()))
                .collect()
        };
        for run in &runs {
            run.stop.set();
        }
        for run in runs {
            let mut handle = run.handle;
            if tokio::time::timeout(Duration::from_secs(5), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
    }

    /// A downloaded message's resource for the reader, without the network;
    /// `None` when the account keeps no mail or this message is not kept.
    pub(crate) async fn resource(&self, account: &str, id: &str) -> Option<Value> {
        let account = account.to_lowercase();
        if self.inner.root.is_none() {
            return None;
        }
        self.start();
        let inner = self.inner.clone();
        let kept = {
            let account = account.clone();
            tokio::task::spawn_blocking(move || inner.settings_of(&account))
                .await
                .ok()?
                .ok()?
        };
        kept.as_ref()?;
        let account = self.inner.account(&account);
        let id = id.to_owned();
        self.inner
            .with_store(&account, None, move |store| store.resource(&id))
            .await
            .ok()
            .flatten()
    }

    /// Signs out, removal or a rebind: stops the account's downloads and
    /// deletes everything kept for it. Errors are reported, never swallowed;
    /// the binding epoch is withdrawn first, so a store that could not be
    /// deleted is never served.
    pub(crate) async fn forget(&self, account: &str) -> Result<()> {
        self.inner.clone().remove(&account.to_lowercase()).await
    }

    /// The `offline.*` methods.
    pub(crate) async fn call(&self, method: &str, params: &Value) -> Result<Value> {
        if self.inner.root.is_none() {
            return Err("offline_unavailable");
        }
        self.start();
        let inner = self.inner.clone();
        match method {
            "offline.environment" => {
                only_keys(params, &["online", "metered"])?;
                let online = params["online"].as_bool().ok_or("invalid_params")?;
                let metered = params["metered"].as_bool().ok_or("invalid_params")?;
                inner
                    .environment
                    .send_replace(Environment { online, metered });
                Ok(json!({}))
            }
            "offline.status" => {
                only_keys(params, &["accountId"])?;
                let wanted = if params.get("accountId").is_some() {
                    Some(account_param(params)?)
                } else {
                    None
                };
                let directory = inner.clone().registered().await?;
                let mut out = Vec::new();
                for (account, provider) in directory {
                    if wanted.as_ref().is_some_and(|w| *w != account) {
                        continue;
                    }
                    out.push(inner.clone().status(&account, supported(&provider)).await?);
                }
                if wanted.is_some() && out.is_empty() {
                    return Err("offline_account_unknown");
                }
                Ok(json!({ "accounts": out }))
            }
            "offline.configure" => {
                only_keys(
                    params,
                    &["accountId", "enabled", "attachments", "budgetBytes"],
                )?;
                let account = account_param(params)?;
                let enabled = params["enabled"].as_bool().ok_or("invalid_params")?;
                match params.get("attachments") {
                    None | Some(Value::Bool(false)) => {}
                    Some(Value::Bool(true)) => return Err("offline_attachments_unsupported"),
                    Some(_) => return Err("invalid_params"),
                }
                let budget = match params.get("budgetBytes") {
                    None => None,
                    Some(value) => Some(
                        value
                            .as_u64()
                            .filter(|n| *n >= 1024 * 1024 && *n <= 1 << 50)
                            .ok_or("invalid_params")?,
                    ),
                };
                inner.clone().require_supported(&account).await?;
                inner
                    .clone()
                    .update(&account, true, move |s| {
                        s.enabled = enabled;
                        if let Some(budget) = budget {
                            s.budget_bytes = budget;
                        }
                    })
                    .await?;
                let handle = inner.account(&account);
                if enabled {
                    inner.launch(&account);
                    handle.wake.notify_one();
                } else {
                    inner.halt(&handle).await;
                    inner.set_state(&handle, State::Disabled, None, None);
                }
                inner.clone().status(&account, true).await
            }
            "offline.pause" | "offline.resume" | "offline.retry" => {
                only_keys(params, &["accountId"])?;
                let account = account_param(params)?;
                let supported = inner.clone().require_registered(&account).await?;
                let paused = method == "offline.pause";
                if method != "offline.retry" {
                    inner
                        .clone()
                        .update(&account, false, move |s| s.paused = paused)
                        .await?;
                }
                let handle = inner.account(&account);
                if method == "offline.retry"
                    && inner.clone().settings_async(&account).await?.is_some()
                {
                    inner
                        .with_store(&handle, None, |store| store.retry())
                        .await?;
                }
                if inner
                    .clone()
                    .settings_async(&account)
                    .await?
                    .is_some_and(|s| s.enabled)
                {
                    inner.launch(&account);
                }
                handle.wake.notify_one();
                if paused {
                    let enabled = inner
                        .clone()
                        .settings_async(&account)
                        .await?
                        .is_some_and(|s| s.enabled);
                    if enabled {
                        inner.set_state(&handle, State::Paused, Some("manual"), None);
                    }
                }
                inner.clone().status(&account, supported).await
            }
            "offline.remove" => {
                only_keys(params, &["accountId"])?;
                let account = account_param(params)?;
                inner.clone().remove(&account).await?;
                Ok(json!({ "removed": true }))
            }
            "offline.list" => {
                only_keys(
                    params,
                    &["accountId", "mailbox", "query", "cursor", "limit", "now"],
                )?;
                let account = account_param(params)?;
                inner.clone().list(&account, params).await
            }
            _ => Err("unknown_method"),
        }
    }

    #[cfg(test)]
    pub(crate) fn inner(&self) -> &Arc<Inner> {
        &self.inner
    }
}

impl Inner {
    fn settings_all(&self) -> Result<BTreeMap<String, Settings>> {
        let mut registry = self.registry.lock().map_err(|_| "offline_store_failed")?;
        if registry.is_none() {
            let root = self.root.as_ref().ok_or("offline_unavailable")?;
            *registry = Some(root.load()?);
        }
        Ok(registry.clone().unwrap_or_default())
    }

    fn settings_of(&self, account: &str) -> Result<Option<Settings>> {
        Ok(self.settings_all()?.remove(account))
    }

    async fn settings_async(self: Arc<Self>, account: &str) -> Result<Option<Settings>> {
        let account = account.to_owned();
        tokio::task::spawn_blocking(move || self.settings_of(&account))
            .await
            .map_err(|_| "worker_failed")?
    }

    /// Changes one account's settings and saves the registry. With `create`, a
    /// missing entry is made (with a fresh epoch); otherwise nothing changes.
    async fn update(
        self: Arc<Self>,
        account: &str,
        create: bool,
        change: impl FnOnce(&mut Settings) + Send + 'static,
    ) -> Result<Option<Settings>> {
        let account = account.to_owned();
        tokio::task::spawn_blocking(move || {
            let root = self.root.as_ref().ok_or("offline_unavailable")?;
            let mut registry = self.registry.lock().map_err(|_| "offline_store_failed")?;
            if registry.is_none() {
                *registry = Some(root.load()?);
            }
            let mut next = registry.clone().unwrap_or_default();
            let entry = match next.get_mut(&account) {
                Some(entry) => entry,
                None if create => next.entry(account.clone()).or_insert_with(Settings::new),
                None => return Ok(None),
            };
            change(entry);
            let changed = entry.clone();
            root.save(&next)?;
            *registry = Some(next);
            Ok(Some(changed))
        })
        .await
        .map_err(|_| "worker_failed")?
    }

    async fn registered(self: Arc<Self>) -> Result<Vec<(String, String)>> {
        let directory = self.directory.clone();
        tokio::task::spawn_blocking(move || directory())
            .await
            .map_err(|_| "worker_failed")?
    }

    /// Whether the account is registered and its provider can keep mail.
    async fn require_registered(self: Arc<Self>, account: &str) -> Result<bool> {
        self.registered()
            .await?
            .into_iter()
            .find(|(id, _)| id == account)
            .map(|(_, provider)| supported(&provider))
            .ok_or("offline_account_unknown")
    }

    async fn require_supported(self: Arc<Self>, account: &str) -> Result<()> {
        if self.require_registered(account).await? {
            Ok(())
        } else {
            Err("offline_unsupported_provider")
        }
    }

    fn account(&self, account: &str) -> Arc<Account> {
        let mut accounts = self
            .accounts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        accounts
            .entry(account.to_owned())
            .or_insert_with(|| {
                Arc::new(Account {
                    id: account.to_owned(),
                    store: Mutex::new(None),
                    status: Mutex::new(Status::default()),
                    run: Mutex::new(None),
                    wake: Notify::new(),
                    emitted: Mutex::new(None),
                })
            })
            .clone()
    }

    /// Starts the account's worker unless one is running.
    fn launch(self: &Arc<Self>, account: &str) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let handle = self.account(account);
        let Ok(mut run) = handle.run.lock() else {
            return;
        };
        if run.as_ref().is_some_and(|r| !r.handle.is_finished()) {
            return;
        }
        let stop = Stop::new();
        let task = tokio::spawn(worker::run(self.clone(), handle.clone(), stop.clone()));
        *run = Some(Run { stop, handle: task });
    }

    /// Stops the account's worker and waits for it to end.
    async fn halt(&self, account: &Arc<Account>) {
        let run = account.run.lock().ok().and_then(|mut r| r.take());
        if let Some(run) = run {
            run.stop.set();
            let mut handle = run.handle;
            if tokio::time::timeout(Duration::from_secs(5), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
    }

    /// Runs `work` on the account's store under its gate, opening the store if
    /// needed. With a `stop`, refuses once it is set, so a stopped run never
    /// writes.
    pub(crate) async fn with_store<T: Send + 'static>(
        self: &Arc<Self>,
        account: &Arc<Account>,
        stop: Option<Arc<Stop>>,
        work: impl FnOnce(&mut Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let inner = self.clone();
        let account = account.clone();
        tokio::task::spawn_blocking(move || {
            let mut gate = account.store.lock().map_err(|_| "offline_store_failed")?;
            if stop.as_ref().is_some_and(|stop| stop.is_set()) {
                return Err("offline_stopped");
            }
            if gate.is_none() {
                *gate = Some(inner.open_store(&account.id)?);
            }
            work(gate.as_mut().ok_or("offline_store_failed")?)
        })
        .await
        .map_err(|_| "worker_failed")?
    }

    fn open_store(&self, account: &str) -> Result<Store> {
        let root = self.root.as_ref().ok_or("offline_unavailable")?;
        let epoch = self
            .settings_of(account)?
            .map(|s| s.epoch)
            .ok_or("offline_not_kept")?;
        match Store::open(root, account, &epoch) {
            // Written under a withdrawn epoch: never served, deleted now.
            Err("offline_store_stale") => {
                root.remove(account)?;
                Store::open(root, account, &epoch)
            }
            result => result,
        }
    }

    /// Withdraws the store's binding and starts it afresh, keeping the
    /// account's preferences: another server or user is now behind it.
    async fn rebind(self: &Arc<Self>, account: &Arc<Account>, binding: String) -> Result<()> {
        let fresh = crate::cache::offline::fresh_epoch();
        self.clone()
            .update(&account.id, false, move |s| {
                s.epoch = fresh;
                s.binding = binding;
            })
            .await?
            .ok_or("offline_not_kept")?;
        let inner = self.clone();
        let handle = account.clone();
        tokio::task::spawn_blocking(move || {
            let mut gate = handle.store.lock().map_err(|_| "offline_store_failed")?;
            *gate = None;
            inner
                .root
                .as_ref()
                .ok_or("offline_unavailable")?
                .remove(&handle.id)
        })
        .await
        .map_err(|_| "worker_failed")?
    }

    async fn remove(self: Arc<Self>, account: &str) -> Result<()> {
        if self.root.is_none() {
            return Ok(());
        }
        // An account that never kept mail (any Gmail or JMAP sign-out, say)
        // has nothing to stop or delete: no file is written, nothing announced.
        let kept = {
            let inner = self.clone();
            let account = account.to_owned();
            tokio::task::spawn_blocking(move || -> Result<bool> {
                let root = inner.root.as_ref().ok_or("offline_unavailable")?;
                Ok(inner.settings_of(&account)?.is_some()
                    || root.account_dir(&account, false)?.is_some())
            })
            .await
            .map_err(|_| "worker_failed")??
        };
        let running = self
            .accounts
            .lock()
            .ok()
            .and_then(|a| a.get(account).cloned())
            .is_some_and(|a| a.run.lock().is_ok_and(|r| r.is_some()));
        if !kept && !running {
            return Ok(());
        }
        let handle = self.account(account);
        self.set_state(&handle, State::Removing, None, None);
        if let Some(run) = handle
            .run
            .lock()
            .ok()
            .and_then(|r| r.as_ref().map(|r| r.stop.clone()))
        {
            run.set();
        }
        // The epoch goes first: whatever happens to the files, they are
        // never served again.
        let withdrawn = {
            let inner = self.clone();
            let account = account.to_owned();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let root = inner.root.as_ref().ok_or("offline_unavailable")?;
                let mut registry = inner.registry.lock().map_err(|_| "offline_store_failed")?;
                let mut next = match registry.clone() {
                    Some(current) => current,
                    None => root.load().unwrap_or_default(),
                };
                if next.remove(&account).is_some() || registry.is_none() {
                    root.save(&next)?;
                }
                *registry = Some(next);
                Ok(())
            })
            .await
            .map_err(|_| "worker_failed")?
        };
        let deleted = {
            let inner = self.clone();
            let handle = handle.clone();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let mut gate = handle.store.lock().map_err(|_| "offline_store_failed")?;
                *gate = None;
                inner
                    .root
                    .as_ref()
                    .ok_or("offline_unavailable")?
                    .remove(&handle.id)
            })
            .await
            .map_err(|_| "worker_failed")?
        };
        self.halt(&handle).await;
        if let Ok(mut status) = handle.status.lock() {
            *status = Status::default();
        }
        self.emit(&handle, true);
        withdrawn.and(deleted)
    }

    /// The account's status, reading counts from its store when it has one.
    async fn status(self: Arc<Self>, account: &str, supported: bool) -> Result<Value> {
        let settings = self.clone().settings_async(account).await?;
        let handle = self.account(account);
        if settings.is_some() {
            let needs_counts = handle.status.lock().map(|s| !s.loaded).unwrap_or(true);
            if needs_counts {
                let _ = self.refresh(&handle, None).await;
            }
        }
        let status = handle
            .status
            .lock()
            .map_err(|_| "offline_store_failed")?
            .clone();
        let sequence = self.sequence.load(Ordering::SeqCst);
        Ok(status.to_json(account, settings.as_ref(), supported, sequence))
    }

    /// Reads the account's counts, space used and last sync from its store.
    pub(crate) async fn refresh(
        self: &Arc<Self>,
        account: &Arc<Account>,
        stop: Option<Arc<Stop>>,
    ) -> Result<()> {
        let (counts, bytes, synced) = self
            .with_store(account, stop, |store| {
                let synced = store
                    .meta("lastSyncedAt")?
                    .and_then(|s| s.parse::<i64>().ok());
                Ok((store.counts()?, store.bytes_used()?, synced))
            })
            .await?;
        if let Ok(mut status) = account.status.lock() {
            status.counts = counts;
            status.bytes_used = bytes;
            status.last_synced_at = synced;
            status.loaded = true;
        }
        Ok(())
    }

    /// Changes the account's state, announcing it at once.
    pub(crate) fn set_state(
        &self,
        account: &Arc<Account>,
        state: State,
        reason: Option<&'static str>,
        retry_at: Option<i64>,
    ) {
        let changed = match account.status.lock() {
            Ok(mut status) => {
                let changed =
                    status.state != state || status.reason != reason || status.retry_at != retry_at;
                status.state = state;
                status.reason = reason;
                status.retry_at = retry_at;
                changed
            }
            Err(_) => false,
        };
        if changed {
            self.emit(account, true);
        }
    }

    /// Announces the account's status: state changes at once, progress at
    /// most twice a second.
    pub(crate) fn emit(&self, account: &Arc<Account>, force: bool) {
        if let Ok(mut emitted) = account.emitted.lock() {
            if !force && emitted.is_some_and(|at| at.elapsed() < Duration::from_millis(500)) {
                return;
            }
            *emitted = Some(Instant::now());
        }
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let settings = self
            .registry
            .lock()
            .ok()
            .and_then(|r| r.as_ref().and_then(|r| r.get(&account.id).cloned()));
        let Ok(status) = account.status.lock().map(|s| s.clone()) else {
            return;
        };
        let value = status.to_json(&account.id, settings.as_ref(), true, sequence);
        let _ = self
            .events
            .send(json!({"jsonrpc":"2.0","method":"offline.progress","params":value}));
    }

    async fn list(self: Arc<Self>, account: &str, params: &Value) -> Result<Value> {
        let mailbox = params["mailbox"].as_str().ok_or("invalid_params")?;
        let query = match params.get("query") {
            None | Some(Value::Null) => "",
            Some(Value::String(q)) => q.as_str(),
            Some(_) => return Err("invalid_params"),
        };
        if mailbox.len() > 4096 || query.len() > 4096 {
            return Err("invalid_params");
        }
        let limit = match params.get("limit") {
            None => 50,
            Some(value) => value
                .as_u64()
                .filter(|n| *n >= 1 && *n <= 500)
                .ok_or("invalid_params")? as usize,
        };
        let now = match params.get("now") {
            None => now_ms(),
            Some(value) => value.as_i64().ok_or("invalid_params")?,
        };
        let key = {
            let digest = Sha256::digest(format!("{account}\n{mailbox}\n{query}").as_bytes());
            digest[..12]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let after = match params.get("cursor") {
            None | Some(Value::Null) => None,
            Some(Value::String(c)) if c.is_empty() => None,
            Some(Value::String(c)) => Some(decode_cursor(c, &key)?),
            Some(_) => return Err("invalid_params"),
        };
        let mut filter = parse_text(query)?;
        let empty = json!({"messages":[],"nextCursor":"","total":0});
        if self.clone().settings_async(account).await?.is_none() {
            return Ok(empty);
        }
        let handle = self.account(account);
        let mailbox = mailbox.to_owned();
        let listed = self
            .with_store(&handle, None, move |store| {
                let mailboxes = store.mailboxes()?;
                let Some(chosen) = choose_mailboxes(&mailboxes, &mailbox, &mut filter)? else {
                    return Ok(None);
                };
                filter.mailboxes = chosen;
                store.list(&filter, after, limit).map(Some)
            })
            .await;
        let (rows, next, total) = match listed {
            Ok(Some(listed)) => listed,
            Ok(None) | Err("offline_not_kept") => return Ok(empty),
            Err(error) => return Err(error),
        };
        let messages = tokio::task::spawn_blocking(move || {
            rows.iter()
                .map(|row| crate::message::content::summarize(row, now))
                .collect::<std::result::Result<Vec<_>, _>>()
        })
        .await
        .map_err(|_| "worker_failed")?
        .map_err(|_| "offline_store_corrupt")?;
        let next = next.map_or_else(String::new, |(date, id)| encode_cursor(&key, date, &id));
        Ok(json!({"messages":messages,"nextCursor":next,"total":total}))
    }
}

fn encode_cursor(key: &str, date: i64, id: &str) -> String {
    URL_SAFE_NO_PAD.encode(json!({"k":key,"d":date,"i":id}).to_string())
}

fn decode_cursor(cursor: &str, key: &str) -> Result<(i64, String)> {
    if cursor.len() > 8192 {
        return Err("invalid_params");
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| "invalid_params")?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_params")?;
    if value["k"] != key {
        return Err("invalid_params");
    }
    Ok((
        value["d"].as_i64().ok_or("invalid_params")?,
        value["i"].as_str().ok_or("invalid_params")?.to_owned(),
    ))
}

/// The mailboxes a list's mailbox query names, and the flag filters its
/// criteria add. `None` when the folder it names is not kept.
fn choose_mailboxes(
    mailboxes: &[crate::cache::offline::MailboxRow],
    query: &str,
    filter: &mut Filter,
) -> Result<Option<Option<Vec<String>>>> {
    let has = |m: &crate::cache::offline::MailboxRow, role: &str| m.roles.iter().any(|r| r == role);
    if let Some(criteria) = query.trim().strip_prefix("search:") {
        criteria_filters(criteria, filter)?;
        // Everything but Trash and Junk; where the server has an All Mail
        // folder, that folder alone (the others only repeat its messages).
        if let Some(all) = mailboxes.iter().find(|m| has(m, "\\all")) {
            return Ok(Some(Some(vec![all.name.clone()])));
        }
        return Ok(Some(Some(
            mailboxes
                .iter()
                .filter(|m| !has(m, "\\trash") && !has(m, "\\junk") && !has(m, "\\flagged"))
                .map(|m| m.name.clone())
                .collect(),
        )));
    }
    let (folder, criteria) = crate::providers::imap::offline::mailbox_query(query)?;
    criteria_filters(&criteria, filter)?;
    let found = if folder.starts_with('\\') {
        let role = folder.to_ascii_lowercase();
        mailboxes.iter().find(|m| has(m, &role))
    } else if folder.eq_ignore_ascii_case("INBOX") {
        mailboxes
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case("INBOX"))
    } else {
        mailboxes.iter().find(|m| m.name == folder)
    };
    Ok(found.map(|m| Some(vec![m.name.clone()])))
}

/// The IMAP search keys a mailbox query carries that a kept store can answer.
fn criteria_filters(criteria: &str, filter: &mut Filter) -> Result<()> {
    for word in criteria.split_whitespace() {
        match word.to_ascii_uppercase().as_str() {
            "ALL" => {}
            "UNSEEN" => filter.unread = Some(true),
            "SEEN" => filter.unread = Some(false),
            "FLAGGED" => filter.starred = Some(true),
            "UNFLAGGED" => filter.starred = Some(false),
            _ => return Err("offline_query_unsupported"),
        }
    }
    Ok(())
}

/// Parses `offline.list`'s search text: words (each matched as a prefix),
/// `"quoted phrases"`, `from:`, `to:`, `subject:`, `is:unread`, `is:read`,
/// `is:starred`, `before:YYYY-MM-DD` and `after:YYYY-MM-DD`. Every term is
/// quoted for FTS5, so no search operator is ever passed through.
fn parse_text(query: &str) -> Result<Filter> {
    let mut filter = Filter::default();
    let mut terms = Vec::new();
    for token in tokens(query) {
        let (field, value) = match token.split_once(':') {
            Some((field, value)) if !field.is_empty() && !token.starts_with('"') => {
                (field.to_ascii_lowercase(), value.to_owned())
            }
            _ => (String::new(), token.clone()),
        };
        let date = |value: &str| -> Result<i64> {
            chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .map(|d| d.and_utc().timestamp_millis())
                .ok_or("offline_query_unsupported")
        };
        match field.as_str() {
            "is" => match value.to_ascii_lowercase().as_str() {
                "unread" => filter.unread = Some(true),
                "read" => filter.unread = Some(false),
                "starred" | "flagged" => filter.starred = Some(true),
                _ => return Err("offline_query_unsupported"),
            },
            "before" => filter.before = Some(date(&value)?),
            "after" => filter.after = Some(date(&value)?),
            "from" | "to" | "subject" => {
                let column = match field.as_str() {
                    "from" => "sender",
                    "to" => "recipients",
                    _ => "subject",
                };
                if let Some(term) = fts_term(&value) {
                    terms.push(format!("{column} : {term}"));
                }
            }
            "" => {
                if let Some(term) = fts_term(&value) {
                    terms.push(term);
                }
            }
            // An unknown operator is searched for as words.
            _ => {
                if let Some(term) = fts_term(&token) {
                    terms.push(term);
                }
            }
        }
    }
    if terms.len() > 32 {
        return Err("offline_query_unsupported");
    }
    if !terms.is_empty() {
        filter.text = Some(terms.join(" AND "));
    }
    Ok(filter)
}

/// Splits on whitespace, keeping a double-quoted phrase whole.
fn tokens(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in query.chars() {
        if c == '"' {
            quoted = !quoted;
            current.push(c);
        } else if c.is_whitespace() && !quoted {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// One FTS5 term: a quoted phrase, matched as a prefix when it is one word.
/// `None` when it has nothing the index tokenizes.
fn fts_term(value: &str) -> Option<String> {
    let phrase = value.trim_matches('"').trim();
    if !phrase.chars().any(char::is_alphanumeric) {
        return None;
    }
    let quoted = format!("\"{}\"", phrase.replace('"', "\"\""));
    Some(if phrase.contains(char::is_whitespace) {
        quoted
    } else {
        format!("{quoted}*")
    })
}
