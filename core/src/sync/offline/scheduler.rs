//! Pacing for retained-mail downloads: the host's network conditions, the
//! stop signal every job watches, the global download permits and the yield
//! to interactive reads between batches.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};

/// The host's report of the network (`offline.environment`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Environment {
    pub(crate) online: bool,
    pub(crate) metered: bool,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            online: true,
            metered: false,
        }
    }
}

/// One run's stop signal. Set once; every wait and every commit checks it.
#[derive(Default)]
pub(crate) struct Stop {
    flag: AtomicBool,
    notify: Notify,
}

impl Stop {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub(crate) fn set(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
    pub(crate) fn is_set(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
    /// Resolves once the stop is set.
    pub(crate) async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_set() {
                return;
            }
            notified.await;
        }
    }
    /// Runs `work` unless the stop comes first; the work is then dropped (a
    /// connection it was using is closed with it).
    pub(crate) async fn guard<T>(
        &self,
        work: impl std::future::Future<Output = T>,
    ) -> Result<T, &'static str> {
        if self.is_set() {
            return Err("offline_stopped");
        }
        tokio::select! {
            biased;
            _ = self.wait() => Err("offline_stopped"),
            result = work => Ok(result),
        }
    }
}

/// Historical downloads in flight across every account.
static DOWNLOADS: Semaphore = Semaphore::const_new(2);

pub(crate) async fn download_permit() -> tokio::sync::SemaphorePermit<'static> {
    DOWNLOADS
        .acquire()
        .await
        .expect("the download semaphore is never closed")
}

/// Waits (a bounded time) while interactive IMAP reads are running, so a
/// message the user opens is never queued behind a background batch.
pub(crate) async fn yield_to_interactive(stop: &Stop) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while crate::providers::imap::interactive_busy()
        && tokio::time::Instant::now() < deadline
        && !stop.is_set()
    {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
