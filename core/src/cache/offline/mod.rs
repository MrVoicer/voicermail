//! Retained mail ("Keep mail on this computer"): one private SQLite store per
//! account under the state directory, beside (never inside) the disposable
//! caches, and the small registry that says which stores are current.
//!
//! The registry is the persistent binding epoch. A store is served only while
//! the registry names its account with the epoch written inside the store, so
//! a store whose account was signed out, rebound or removed is never read again
//! after a restart, even if deleting its files failed: the registry entry goes
//! first and a store without a current entry is deleted on sight.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};

mod store;
#[cfg(all(test, unix))]
mod tests;
pub(crate) use store::{Counts, Entry, Filter, Kept, MailboxRow, Pending, Store, keep};

type Result<T> = std::result::Result<T, &'static str>;

/// Every account's store lives below `<state>/omamail/offline`.
const DIRECTORY: &str = "offline";
const REGISTRY: &str = "accounts.json";
pub(crate) const DATABASE: &str = "mail.sqlite3";
/// The database and the sidecar files SQLite keeps beside it.
pub(crate) const FILES: [&str; 3] = ["mail.sqlite3", "mail.sqlite3-wal", "mail.sqlite3-shm"];
/// The default storage limit for one account.
pub(crate) const DEFAULT_BUDGET: u64 = 10 * 1024 * 1024 * 1024;

/// One account's durable retention preferences. Rust owns these; the UI only
/// reads them back through `offline.status`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    /// The binding epoch the account's store must carry to be served.
    pub(crate) epoch: String,
    pub(crate) enabled: bool,
    pub(crate) paused: bool,
    pub(crate) budget_bytes: u64,
    /// A digest of the server and user the store was filled from; empty until
    /// the first sign-in. Another server behind the address starts it afresh.
    #[serde(default)]
    pub(crate) binding: String,
}

impl Settings {
    pub(crate) fn new() -> Self {
        Self {
            epoch: fresh_epoch(),
            enabled: false,
            paused: false,
            budget_bytes: DEFAULT_BUDGET,
            binding: String::new(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Registry {
    version: u32,
    accounts: BTreeMap<String, Settings>,
}

/// A new binding epoch: never reused, so a store written under an earlier one
/// can never match again.
pub(crate) fn fresh_epoch() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hash = Sha256::new();
    hash.update(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_le_bytes(),
    );
    hash.update(std::process::id().to_le_bytes());
    hash.update(COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    // Per-process random keys, so two processes started together differ too.
    use std::hash::{BuildHasher, Hasher};
    let mut random = std::collections::hash_map::RandomState::new().build_hasher();
    random.write_u64(0);
    hash.update(random.finish().to_le_bytes());
    hex(&hash.finalize()[..16])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The directory name of an account's store: a digest, so an address never
/// forms a path.
pub(crate) fn account_directory(account: &str) -> String {
    hex(&Sha256::digest(account.to_lowercase().as_bytes())[..16])
}

/// Where retained mail lives, below one state root.
#[derive(Clone, Debug)]
pub(crate) struct Root {
    state: PathBuf,
}

impl Root {
    pub(crate) fn new(state: PathBuf) -> Self {
        Self { state }
    }
    fn offline(&self, create: bool) -> Result<Option<File>> {
        crate::platform::private_fs::directories(
            &self.state,
            &[crate::platform::dirs::APP_DIRECTORY, DIRECTORY],
            create,
        )
    }
    pub(crate) fn account_dir(&self, account: &str, create: bool) -> Result<Option<File>> {
        let name = account_directory(account);
        crate::platform::private_fs::directories(
            &self.state,
            &[crate::platform::dirs::APP_DIRECTORY, DIRECTORY, &name],
            create,
        )
    }
    pub(crate) fn database_path(&self, account: &str) -> PathBuf {
        self.state
            .join(crate::platform::dirs::APP_DIRECTORY)
            .join(DIRECTORY)
            .join(account_directory(account))
            .join(DATABASE)
    }
    /// Every account's settings. A missing registry is an empty one.
    pub(crate) fn load(&self) -> Result<BTreeMap<String, Settings>> {
        let Some(dir) = self.offline(false)? else {
            return Ok(BTreeMap::new());
        };
        let Some(mut file) = crate::platform::private_fs::open_private(&dir, REGISTRY, false)?
        else {
            return Ok(BTreeMap::new());
        };
        let mut bytes = Vec::new();
        use std::io::Read;
        (&mut file)
            .take(4 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|_| "offline_store_unavailable")?;
        let registry: Registry =
            serde_json::from_slice(&bytes).map_err(|_| "offline_store_corrupt")?;
        Ok(registry.accounts)
    }
    /// Replaces the registry atomically.
    pub(crate) fn save(&self, accounts: &BTreeMap<String, Settings>) -> Result<()> {
        let dir = self.offline(true)?.ok_or("offline_store_unavailable")?;
        let bytes = serde_json::to_vec(&Registry {
            version: 1,
            accounts: accounts.clone(),
        })
        .map_err(|_| "offline_store_unavailable")?;
        crate::platform::private_fs::atomic_replace(&dir, REGISTRY, &bytes)
    }
    /// Deletes an account's store files and its directory. A file that cannot
    /// be deleted is reported; the caller has already withdrawn its epoch, so
    /// it is never served.
    pub(crate) fn remove(&self, account: &str) -> Result<()> {
        let Some(dir) = self.account_dir(account, false)? else {
            return Ok(());
        };
        let mut result = Ok(());
        for name in FILES {
            if let Err(error) = crate::platform::private_fs::remove_owned(&dir, name) {
                result = Err(error);
            }
        }
        drop(dir);
        if result.is_ok() {
            let path = self.database_path(account);
            if let Some(parent) = path.parent()
                && let Err(error) = std::fs::remove_dir(parent)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                result = Err("offline_remove_failed");
            }
        }
        result.map_err(|_| "offline_remove_failed")
    }
    /// The account directories present on disk, by name.
    pub(crate) fn directories(&self) -> Result<Vec<String>> {
        let Some(dir) = self.offline(false)? else {
            return Ok(Vec::new());
        };
        Ok(crate::platform::private_fs::names(&dir)?
            .into_iter()
            .filter(|name| name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect())
    }
    /// Deletes a store directory no registry entry names.
    pub(crate) fn remove_directory(&self, name: &str) -> Result<()> {
        let Some(dir) = crate::platform::private_fs::directories(
            &self.state,
            &[crate::platform::dirs::APP_DIRECTORY, DIRECTORY, name],
            false,
        )?
        else {
            return Ok(());
        };
        for file in FILES {
            crate::platform::private_fs::remove_owned(&dir, file)?;
        }
        drop(dir);
        let path = self
            .state
            .join(crate::platform::dirs::APP_DIRECTORY)
            .join(DIRECTORY)
            .join(name);
        match std::fs::remove_dir(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("offline_remove_failed"),
        }
    }
    /// Free space on the filesystem that holds the stores, when known.
    pub(crate) fn free_space(&self) -> Option<u64> {
        free_space(&self.state)
    }
}

#[cfg(unix)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)]
    Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(not(unix))]
fn free_space(_: &Path) -> Option<u64> {
    None
}
