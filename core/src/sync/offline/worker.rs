//! One account's download loop: wait for the conditions to allow it, list and
//! inventory every folder, download what is missing newest first, then
//! reconcile periodically. Failures back off; a refused sign-in waits for the
//! user.
use super::{
    Account, Inner, Result, inventory,
    progress::State,
    scheduler::{Stop, download_permit, yield_to_interactive},
};
use crate::cache::offline::{Kept, Pending, keep};
use crate::providers::imap::offline::{LARGE, Session};
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// The most messages, and bytes, one whole-message request asks for.
const BATCH_MESSAGES: usize = 25;
const BATCH_BYTES: u64 = 4 * 1024 * 1024;
/// How many pending messages the next batch is chosen from.
const LOOKAHEAD: usize = 64;

enum Outcome {
    /// Everything listed is downloaded.
    Done,
    /// Pause, removal or the network changed: look at the conditions again.
    Interrupted,
    /// Time to inventory again before downloading more.
    Again,
    /// Storage limit or free space reached.
    Blocked(&'static str),
}

/// A refused sign-in: only the user can fix it.
fn sign_in(error: &str) -> bool {
    (error.starts_with("mail_auth_") && error != "mail_auth_unavailable")
        || (error.starts_with("auth_") && error != "auth_timeout")
        || error == "imap_auth_failed"
}

/// The store itself failed: retrying will not help.
fn store_error(error: &str) -> bool {
    matches!(
        error,
        "offline_store_corrupt" | "offline_store_unavailable" | "cache_unsafe_path"
    )
}

/// A message's own fault: recorded against it, and the download goes on.
fn item_error(error: &str) -> bool {
    matches!(
        error,
        "imap_message_incomplete"
            | "invalid_message"
            | "message_too_large"
            | "imap_response_too_complex"
            | "imap_invalid_response"
            | "mail_response_too_large"
            | "imap_command_failed"
            | "imap_part_missing"
            | "too_many_mime_parts"
            | "offline_message_missing"
    )
}

pub(super) async fn run(inner: Arc<Inner>, account: Arc<Account>, stop: Arc<Stop>) {
    let mut failures: u32 = 0;
    let mut environment = inner.environment.subscribe();
    loop {
        if stop.is_set() {
            return;
        }
        let _ = inner.refresh(&account, Some(stop.clone())).await;
        // Settings, then the network: a pause persisted before the network
        // changed is always seen together with that change.
        let settings = match inner.clone().settings_async(&account.id).await {
            Ok(Some(settings)) => settings,
            _ => return,
        };
        if !settings.enabled {
            inner.set_state(&account, State::Disabled, None, None);
            return;
        }
        let conditions = *environment.borrow_and_update();
        let wait = if settings.paused {
            inner.set_state(&account, State::Paused, Some("manual"), None);
            None
        } else if !conditions.online {
            inner.set_state(&account, State::Waiting, Some("offline"), None);
            None
        } else if conditions.metered {
            inner.set_state(&account, State::Waiting, Some("metered"), None);
            None
        } else {
            match cycle(&inner, &account, &stop).await {
                Ok(Outcome::Done) => {
                    failures = 0;
                    let now = super::now_ms();
                    let _ = inner
                        .with_store(&account, Some(stop.clone()), move |store| {
                            store.set_meta("lastSyncedAt", &now.to_string())
                        })
                        .await;
                    let _ = inner.refresh(&account, Some(stop.clone())).await;
                    inner.set_state(&account, State::UpToDate, None, None);
                    inner.emit(&account, true);
                    Some(inner.timing.reconcile)
                }
                Ok(Outcome::Interrupted | Outcome::Again) => continue,
                Ok(Outcome::Blocked(reason)) => {
                    let _ = inner.refresh(&account, Some(stop.clone())).await;
                    inner.set_state(&account, State::Paused, Some(reason), None);
                    Some(inner.timing.recheck)
                }
                Err(_) if stop.is_set() => return,
                Err(error) if sign_in(error) => {
                    inner.set_state(&account, State::NeedsAttention, Some("signIn"), None);
                    None
                }
                Err(error) if store_error(error) => {
                    inner.set_state(&account, State::NeedsAttention, Some("error"), None);
                    None
                }
                Err(_) => {
                    failures = failures.saturating_add(1);
                    let delay = backoff(&inner, failures);
                    let retry_at = super::now_ms() + delay.as_millis() as i64;
                    inner.set_state(&account, State::Backoff, Some("error"), Some(retry_at));
                    Some(delay)
                }
            }
        };
        let sleep = async {
            match wait {
                Some(delay) => tokio::time::sleep(delay).await,
                None => std::future::pending().await,
            }
        };
        let changed = async {
            if environment.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            _ = stop.wait() => return,
            _ = account.wake.notified() => {}
            _ = changed => {}
            _ = sleep => {}
        }
    }
}

/// Exponential, capped, with a little jitter so accounts drift apart.
fn backoff(inner: &Inner, failures: u32) -> Duration {
    let base = inner.timing.backoff;
    let exponent = failures.saturating_sub(1).min(16);
    let delay = base
        .saturating_mul(1u32 << exponent)
        .min(inner.timing.max_backoff);
    let jitter = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos()
        % 1000) as u64;
    delay + Duration::from_millis(jitter * delay.as_millis().min(1000) as u64 / 1000 / 4)
}

async fn cycle(inner: &Arc<Inner>, account: &Arc<Account>, stop: &Arc<Stop>) -> Result<Outcome> {
    // Paused, disabled or offline since the conditions were read: no
    // connection is made.
    if interruption(inner, account, stop)() {
        return Ok(Outcome::Interrupted);
    }
    let exact = account
        .status
        .lock()
        .map(|s| s.counts.exact)
        .unwrap_or(false);
    if !exact {
        inner.set_state(account, State::Discovering, None, None);
    }
    let params = stop.guard((inner.resolve)(account.id.clone())).await??;
    // Another server or user behind the account: start its store afresh.
    let binding = {
        use sha2::{Digest, Sha256};
        Sha256::digest(crate::providers::imap::offline::binding(&params).as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let current = inner
        .clone()
        .settings_async(&account.id)
        .await?
        .ok_or("offline_not_kept")?;
    if current.binding.is_empty() {
        let binding = binding.clone();
        inner
            .clone()
            .update(&account.id, false, move |s| s.binding = binding)
            .await?;
    } else if current.binding != binding {
        stop.guard(inner.rebind(account, binding)).await??;
        inner.refresh(account, Some(stop.clone())).await?;
        inner.set_state(account, State::Discovering, None, None);
    }
    let mut session = connect(stop, &params).await?;
    let folders = session.folders();
    let rows: Vec<_> = folders
        .iter()
        .map(|f| crate::cache::offline::MailboxRow {
            name: f.name.clone(),
            display: f.display.clone(),
            delimiter: f.delimiter.clone(),
            roles: f.roles.clone(),
            validity: None,
            uid_next: None,
            inventoried: false,
        })
        .collect();
    inner
        .with_store(account, Some(stop.clone()), move |store| {
            store.set_mailboxes(&rows)
        })
        .await?;
    let interrupted = interruption(inner, account, stop);
    for folder in &folders {
        if interrupted() {
            return Ok(Outcome::Interrupted);
        }
        if !session.usable() {
            session = open(inner, account, stop).await?;
        }
        match inventory::folder(inner, account, stop, &mut session, folder, &interrupted).await {
            Ok(inventory::Pass::Complete) => {}
            Ok(inventory::Pass::Interrupted) => return Ok(Outcome::Interrupted),
            // A folder that vanished or refuses SELECT since the listing is
            // left as it was; the next listing settles it.
            Err("imap_command_failed") => {}
            Err(error) => return Err(error),
        }
        inner.refresh(account, Some(stop.clone())).await?;
        inner.emit(account, false);
    }
    let outcome = download(inner, account, stop, &mut session, &interrupted).await?;
    // No command is in flight here: a healthy connection serves interactive
    // reads next.
    if session.usable() {
        session.finish().await;
    }
    Ok(outcome)
}

/// A new connection with freshly resolved credentials (an OAuth token may
/// have expired since the pass began).
async fn open(inner: &Arc<Inner>, account: &Arc<Account>, stop: &Arc<Stop>) -> Result<Session> {
    let params = stop.guard((inner.resolve)(account.id.clone())).await??;
    connect(stop, &params).await
}

async fn connect(stop: &Arc<Stop>, params: &Value) -> Result<Session> {
    stop.guard(async {
        tokio::time::timeout(Duration::from_secs(60), Session::open(params))
            .await
            .unwrap_or(Err("request_timed_out"))
    })
    .await?
}

/// Whether the run should stop what it is doing: removed, disabled, paused, or
/// the network went away or became metered.
fn interruption(
    inner: &Arc<Inner>,
    account: &Arc<Account>,
    stop: &Arc<Stop>,
) -> impl Fn() -> bool + Send + Sync + use<> {
    let inner = inner.clone();
    let account = account.id.clone();
    let stop = stop.clone();
    move || {
        if stop.is_set() {
            return true;
        }
        let conditions = *inner.environment.borrow();
        if !conditions.online || conditions.metered {
            return true;
        }
        match inner.registry.lock() {
            Ok(registry) => !registry
                .as_ref()
                .and_then(|r| r.get(&account))
                .is_some_and(|s| s.enabled && !s.paused),
            Err(_) => true,
        }
    }
}

async fn download(
    inner: &Arc<Inner>,
    account: &Arc<Account>,
    stop: &Arc<Stop>,
    session: &mut Session,
    interrupted: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Outcome> {
    // Inventory can itself take longer than the reconciliation interval.
    // Give each completed inventory a fresh window to make download progress.
    let started = Instant::now();
    loop {
        if interrupted() {
            return Ok(Outcome::Interrupted);
        }
        if started.elapsed() >= inner.timing.reconcile {
            return Ok(Outcome::Again);
        }
        let pending = inner
            .with_store(account, Some(stop.clone()), |store| {
                store.pending(LOOKAHEAD)
            })
            .await?;
        let Some(first) = pending.first().cloned() else {
            return Ok(Outcome::Done);
        };
        inner.set_state(account, State::Downloading, None, None);
        let large = first.size > LARGE;
        let batch: Vec<Pending> = if large {
            vec![first.clone()]
        } else {
            let mut bytes = 0u64;
            pending
                .into_iter()
                .filter(|p| {
                    p.mailbox == first.mailbox && p.validity == first.validity && p.size <= LARGE
                })
                .take_while(|p| {
                    bytes += p.size;
                    bytes <= BATCH_BYTES || p.id == first.id
                })
                .take(BATCH_MESSAGES)
                .collect()
        };
        let batch = match space(inner, account, stop, batch).await? {
            Ok(batch) => batch,
            Err(reason) => return Ok(Outcome::Blocked(reason)),
        };
        yield_to_interactive(stop).await;
        if !session.usable() {
            *session = open(inner, account, stop).await?;
        }
        let uids: Vec<u32> = batch.iter().map(|p| p.uid).collect();
        let fetched = {
            let _permit = stop.guard(download_permit()).await?;
            stop.guard(session.fetch(&first.mailbox, first.validity, &uids, large))
                .await?
        };
        match fetched {
            Ok(messages) => {
                if let Some(outcome) = store_all(inner, account, stop, &batch, messages).await? {
                    return Ok(outcome);
                }
            }
            // The folder's generation changed: inventory it again.
            Err("imap_message_expired") => {
                let mailbox = first.mailbox.clone();
                inner
                    .with_store(account, Some(stop.clone()), move |store| {
                        store.reset_mailbox(&mailbox, 0)
                    })
                    .await?;
                return Ok(Outcome::Again);
            }
            Err(error) if item_error(error) && batch.len() > 1 => {
                // One message spoiled the batch: read each on its own.
                for one in &batch {
                    if interrupted() {
                        return Ok(Outcome::Interrupted);
                    }
                    if !session.usable() {
                        *session = open(inner, account, stop).await?;
                    }
                    let result = {
                        let _permit = stop.guard(download_permit()).await?;
                        stop.guard(session.fetch(&one.mailbox, one.validity, &[one.uid], false))
                            .await?
                    };
                    match result {
                        Ok(messages) => {
                            if let Some(outcome) =
                                store_all(inner, account, stop, std::slice::from_ref(one), messages)
                                    .await?
                            {
                                return Ok(outcome);
                            }
                        }
                        Err(error) if item_error(error) => {
                            fail(inner, account, stop, one, error).await?
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Err(error) if item_error(error) => fail(inner, account, stop, &first, error).await?,
            Err(error) => return Err(error),
        }
        let _ = inner
            .with_store(account, Some(stop.clone()), |store| store.checkpoint())
            .await;
        let _ = inner.refresh(account, Some(stop.clone())).await;
        inner.emit(account, false);
    }
}

async fn fail(
    inner: &Arc<Inner>,
    account: &Arc<Account>,
    stop: &Arc<Stop>,
    pending: &Pending,
    error: &'static str,
) -> Result<()> {
    let id = pending.id.clone();
    inner
        .with_store(account, Some(stop.clone()), move |store| {
            store.fail(&id, error)
        })
        .await
}

/// The part of the next batch the storage limit and the free space leave
/// room for, or why there is none.
async fn space(
    inner: &Arc<Inner>,
    account: &Arc<Account>,
    stop: &Arc<Stop>,
    batch: Vec<Pending>,
) -> Result<std::result::Result<Vec<Pending>, &'static str>> {
    let budget = inner
        .clone()
        .settings_async(&account.id)
        .await?
        .map_or(0, |s| s.budget_bytes);
    let used = inner
        .with_store(account, Some(stop.clone()), |store| store.bytes_used())
        .await?;
    // A message's own size is a fair estimate of what it adds once its
    // attachments are reduced to locators; each commit checks the real size.
    let room = budget.saturating_sub(used);
    let mut wanted = 0u64;
    let batch: Vec<Pending> = batch
        .into_iter()
        .take_while(|p| {
            wanted = wanted.saturating_add(p.size);
            wanted <= room
        })
        .collect();
    if batch.is_empty() {
        return Ok(Err("budget"));
    }
    let wanted: u64 = batch.iter().map(|p| p.size).sum();
    let reserve = inner.timing.reserve;
    let free = {
        let inner = inner.clone();
        tokio::task::spawn_blocking(move || inner.root.as_ref().and_then(|r| r.free_space()))
            .await
            .map_err(|_| "worker_failed")?
    };
    if free.is_some_and(|free| free < reserve.saturating_add(wanted)) {
        return Ok(Err("lowDisk"));
    }
    Ok(Ok(batch))
}

/// Stores a batch's messages, each checked against the budget at commit, and
/// records the ones the answer left out.
async fn store_all(
    inner: &Arc<Inner>,
    account: &Arc<Account>,
    stop: &Arc<Stop>,
    batch: &[Pending],
    messages: Vec<Value>,
) -> Result<Option<Outcome>> {
    let mut answered = Vec::new();
    for message in messages {
        let id = message["id"].as_str().unwrap_or("").to_owned();
        answered.push(id.clone());
        let kept: Result<Kept> = tokio::task::spawn_blocking(move || keep(&message))
            .await
            .map_err(|_| "worker_failed")?;
        let kept = match kept {
            Ok(kept) => kept,
            Err(error) => {
                if let Some(pending) = batch.iter().find(|p| p.id == id) {
                    fail(inner, account, stop, pending, error).await?;
                }
                continue;
            }
        };
        let budget = inner
            .clone()
            .settings_async(&account.id)
            .await?
            .map_or(0, |s| s.budget_bytes);
        let stored = inner
            .with_store(account, Some(stop.clone()), move |store| {
                if store.bytes_used()?.saturating_add(kept.bytes()) > budget {
                    return Ok(false);
                }
                store.commit(&kept).map(|_| true)
            })
            .await?;
        if !stored {
            return Ok(Some(Outcome::Blocked("budget")));
        }
    }
    for pending in batch.iter().filter(|p| !answered.contains(&p.id)) {
        fail(inner, account, stop, pending, "offline_message_missing").await?;
    }
    Ok(None)
}
