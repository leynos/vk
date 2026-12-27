//! Keep the quota ledger in a file that cooperating processes share.
//!
//! Updates are serialized by a separate lock file that exists only while one
//! process rewrites the ledger, and the ledger is replaced atomically, so a
//! reader never sees half a write. The lock is taken only for the local
//! read-modify-write; it is never held across a request or a sleep.
//!
//! The lock is a kernel advisory lock on a file that is never removed, so
//! at most one process holds it however the others arrive, and a process
//! that dies holding it releases it by dying. `cap_std` opens the file within
//! the state directory and `fd-lock` locks it, because `cap_std` offers no
//! locks of its own.

use std::io;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use cap_std::ambient_authority;
use cap_std::fs::{Dir, File, OpenOptions};
use fd_lock::RwLock;
use ortho_config::EnvSource;
use thiserror::Error;

use super::model::{LEDGER_VERSION, Ledger};
use crate::fs_access::open_owned_dir;

/// Ledger file name within the state directory.
const LEDGER_FILE: &str = "watch-ledger.json";
/// Lock file name within the state directory.
const LOCK_FILE: &str = "watch-ledger.lock";
/// Largest ledger that is read; a real one is a few hundred bytes.
const MAX_LEDGER_BYTES: u64 = 256 * 1024;
/// Attempts to take the lock before giving up.
const LOCK_ATTEMPTS: u32 = 50;
/// Pause between attempts. Holders keep the lock for one small file
/// rewrite, so the whole wait is bounded at a tenth of a second.
const LOCK_RETRY_PAUSE: Duration = Duration::from_millis(2);
/// Why the ledger could not be updated.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreError {
    /// No variable locates the user's state directory.
    #[error("no state directory is configured")]
    NoStateDirectory,
    /// The directory or a file in it could not be used.
    #[error("the ledger could not be read or written ({0:?})")]
    Io(io::ErrorKind),
    /// Another process kept the lock for too long.
    #[error("the ledger is locked by another process")]
    Locked,
    /// The ledger is not a ledger this version can interpret.
    #[error("the ledger is corrupt or from another version")]
    Unreadable,
    /// The blocking worker stopped before reporting its result.
    #[error("the ledger worker stopped unexpectedly")]
    WorkerStopped,
}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// Run one owned ledger operation outside the async executor.
///
/// This adapter is shared by admission, settlement, and stream capability.
/// Once dispatched, a cancelled caller does not stop the worker: a written
/// reservation must remain in the ledger until settled or expired as spent.
pub(super) async fn run_blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| StoreError::WorkerStopped)?
}

/// Where the ledger lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LedgerStore {
    /// State directory, when one could be located.
    directory: Option<PathBuf>,
}

impl LedgerStore {
    /// Locate the ledger under the user's state directory.
    ///
    /// `XDG_STATE_HOME` is used when set, otherwise `~/.local/state`. The
    /// directory is outside any worktree, so every checkout shares one
    /// ledger.
    pub(crate) fn locate(env: &dyn EnvSource) -> Self {
        let non_empty = |key: &str| env.get(key).filter(|value| !value.is_empty());
        let directory = non_empty("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                non_empty("HOME").map(|home| PathBuf::from(home).join(".local").join("state"))
            })
            .map(|state| state.join("vk"));
        Self { directory }
    }

    /// Answer `query` from the ledger without locking, writing, or creating
    /// anything.
    ///
    /// A writer replaces the ledger by renaming a whole file over it, so a
    /// reader without the lock still sees one complete ledger.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the ledger exists but cannot be read.
    pub(crate) fn peek<T>(&self, query: impl FnOnce(&Ledger) -> T) -> Result<T, StoreError> {
        let path = self
            .directory
            .as_ref()
            .ok_or(StoreError::NoStateDirectory)?;
        match Dir::open_ambient_dir(path, ambient_authority()) {
            Ok(directory) => read(&directory).map(|ledger| query(&ledger)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(query(&Ledger::default())),
            Err(error) => Err(error.into()),
        }
    }

    /// Read the ledger, apply `change`, and write it back, all under the
    /// lock.
    ///
    /// # Errors
    ///
    /// Returns a [`StoreError`] when the ledger cannot be locked, read, or
    /// written. Nothing is written in that case, and `change` has run at
    /// most once.
    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut Ledger) -> T) -> Result<T, StoreError> {
        let path = self
            .directory
            .as_ref()
            .ok_or(StoreError::NoStateDirectory)?;
        let directory = open_owned_dir(path)?;
        let mut lock = RwLock::new(lock_file(&directory)?);
        // The guard is used inside the loop rather than returned from it,
        // which every borrow checker this crate is built with accepts. It
        // releases the lock when the arm ends; so would the death of the
        // process.
        for _attempt in 0..LOCK_ATTEMPTS {
            match lock.try_write() {
                Ok(_held) => return rewrite(&directory, change),
                Err(error) if error.kind() != io::ErrorKind::WouldBlock => {
                    return Err(error.into());
                }
                Err(_) => thread::sleep(LOCK_RETRY_PAUSE),
            }
        }
        Err(StoreError::Locked)
    }
}

/// Read the ledger, apply `change`, and write it back. The caller holds
/// the lock.
fn rewrite<T>(directory: &Dir, change: impl FnOnce(&mut Ledger) -> T) -> Result<T, StoreError> {
    let mut ledger = read(directory)?;
    let result = change(&mut ledger);
    write(directory, &ledger)?;
    Ok(result)
}

/// Open the file the lock is taken on, creating it on first use.
fn lock_file(directory: &Dir) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    directory.open_with(LOCK_FILE, &options)
}

/// Read the ledger, or an empty one when none has been written yet.
fn read(directory: &Dir) -> Result<Ledger, StoreError> {
    let metadata = match directory.metadata(LEDGER_FILE) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Ledger::default()),
        Err(error) => return Err(error.into()),
    };
    if metadata.len() > MAX_LEDGER_BYTES {
        return Err(StoreError::Unreadable);
    }
    let text = directory.read_to_string(LEDGER_FILE)?;
    let ledger: Ledger = serde_json::from_str(&text).map_err(|_| StoreError::Unreadable)?;
    if ledger.version != LEDGER_VERSION {
        return Err(StoreError::Unreadable);
    }
    Ok(ledger)
}

/// Replace the ledger atomically.
fn write(directory: &Dir, ledger: &Ledger) -> Result<(), StoreError> {
    let text = serde_json::to_string(ledger).map_err(|_| StoreError::Unreadable)?;
    // Never replace a readable ledger with one our own reader rejects.
    if text.len() as u64 > MAX_LEDGER_BYTES {
        return Err(StoreError::Unreadable);
    }
    // The lock makes this process the only writer, so one temporary name
    // is enough; a leftover from a crash is simply overwritten.
    let temporary = format!("{LEDGER_FILE}.tmp");
    directory.write(&temporary, text)?;
    directory.rename(&temporary, directory, LEDGER_FILE)?;
    Ok(())
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
