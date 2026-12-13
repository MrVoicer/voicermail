//! An account's retained-mail status: the object `offline.status` answers and
//! `offline.progress` announces.
use crate::cache::offline::{Counts, Settings};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Disabled,
    Discovering,
    Downloading,
    UpToDate,
    Paused,
    Waiting,
    Backoff,
    NeedsAttention,
    Removing,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Discovering => "discovering",
            Self::Downloading => "downloading",
            Self::UpToDate => "upToDate",
            Self::Paused => "paused",
            Self::Waiting => "waiting",
            Self::Backoff => "backoff",
            Self::NeedsAttention => "needsAttention",
            Self::Removing => "removing",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Status {
    pub(crate) state: State,
    pub(crate) reason: Option<&'static str>,
    pub(crate) counts: Counts,
    pub(crate) bytes_used: u64,
    pub(crate) retry_at: Option<i64>,
    pub(crate) last_synced_at: Option<i64>,
    /// Whether the counts were read from the store since it was opened.
    pub(crate) loaded: bool,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            state: State::Disabled,
            reason: None,
            counts: Counts::default(),
            bytes_used: 0,
            retry_at: None,
            last_synced_at: None,
            loaded: false,
        }
    }
}

impl Status {
    pub(crate) fn to_json(
        &self,
        account: &str,
        settings: Option<&Settings>,
        supported: bool,
        sequence: u64,
    ) -> Value {
        let enabled = settings.is_some_and(|s| s.enabled);
        json!({
            "accountId": account,
            "enabled": enabled,
            "supported": supported,
            "state": self.state.name(),
            "reason": self.reason,
            "downloaded": self.counts.downloaded,
            "total": self.counts.total,
            "totalExact": self.counts.exact,
            "failed": self.counts.failed,
            "bytesUsed": self.bytes_used,
            "budgetBytes": settings.map_or(crate::cache::offline::DEFAULT_BUDGET, |s| s.budget_bytes),
            "retryAt": self.retry_at,
            "lastSyncedAt": self.last_synced_at,
            "sequence": sequence,
        })
    }
}
