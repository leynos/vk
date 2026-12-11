//! Keep the quota ledger in a file that cooperating processes share.
//!
//! Updates are serialized by a separate lock file that exists only while one
//! process rewrites the ledger, and the ledger is replaced atomically, so a
//! reader never sees half a write. The lock is taken only for the local
//! read-modify-write; it is never held across a request or a sleep.
//!
//! The lock is the file's existence, created exclusively through `cap_std`,
//! which offers no kernel file locks. A process that dies inside the few
//! milliseconds it holds the lock leaves the file behind, so a lock older
//! than [`LOCK_STALE_AFTER`] is removed by whoever finds it. Two processes
//! that find the same stale lock at the same instant could both proceed; the
//! worst outcome is one lost count, which GitHub's next reply corrects.

use std::io;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use cap_std::time::SystemClock;
use ortho_config::EnvSource;
use thiserror::Error;

use super::model::{LEDGER_VERSION, Ledger};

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
/// Age at which a lock is taken to belong to a process that died. It is a
/// thousand times longer than a healthy holder needs.
const LOCK_STALE_AFTER: Duration = Duration::from_secs(10);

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
}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// Where the ledger lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LedgerStore {
    /// State directory, when one could be located.
    directory: Option<PathBuf>,
    /// Age at which another process's lock is presumed abandoned.
    stale_after: Duration,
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
        Self {
            directory,
            stale_after: LOCK_STALE_AFTER,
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
        Dir::create_ambient_dir_all(path, ambient_authority())?;
        let directory = Dir::open_ambient_dir(path, ambient_authority())?;
        let _held = take(&directory, self.stale_after)?;
        let mut ledger = read(&directory)?;
        let result = change(&mut ledger);
        write(&directory, &ledger)?;
        Ok(result)
    }
}

/// The lock, held until dropped.
struct Held<'a> {
    /// Directory the lock file lives in.
    directory: &'a Dir,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // If the file cannot be removed it goes stale and the next process
        // to find it removes it; there is nobody to report the failure to.
        drop(self.directory.remove_file(LOCK_FILE));
    }
}

/// Take the lock, waiting briefly for another holder and removing a lock
/// whose holder is presumed dead.
fn take(directory: &Dir, stale_after: Duration) -> Result<Held<'_>, StoreError> {
    let mut exclusive = OpenOptions::new();
    exclusive.create_new(true).write(true);
    for _attempt in 0..LOCK_ATTEMPTS {
        match directory.open_with(LOCK_FILE, &exclusive) {
            Ok(_file) => return Ok(Held { directory }),
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
            Err(_) if is_stale(directory, stale_after) => {
                // Losing the race to remove it is fine: the next attempt
                // contends for the lock like any other.
                drop(directory.remove_file(LOCK_FILE));
            }
            Err(_) => thread::sleep(LOCK_RETRY_PAUSE),
        }
    }
    Err(StoreError::Locked)
}

/// Whether the lock file is older than any live holder would leave it.
fn is_stale(directory: &Dir, stale_after: Duration) -> bool {
    let clock = SystemClock::new(ambient_authority());
    directory
        .metadata(LOCK_FILE)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| clock.elapsed(modified).is_ok_and(|age| age >= stale_after))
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
