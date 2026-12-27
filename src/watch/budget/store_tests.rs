//! Tests for the shared ledger file.

use std::path::{Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use ortho_config::MapEnv;
use rstest::{fixture, rstest};
use tempfile::TempDir;

use super::{LEDGER_FILE, LOCK_FILE, LedgerStore, StoreError};
use crate::watch::budget::model::{Allowance, Ledger};

/// Fallible state-home setup for each store test.
type StateHome = std::io::Result<TempDir>;
/// A test outcome that preserves fixture and ledger errors.
type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A state home that is removed when the test ends.
#[fixture]
fn state_home() -> std::io::Result<TempDir> {
    TempDir::new()
}

/// A store whose state home is `home`.
fn store_in(home: &Path) -> LedgerStore {
    LedgerStore::locate(&MapEnv::new().with_var("XDG_STATE_HOME", home))
}

/// The `vk` state directory under `home`, created if need be.
fn vk_directory(home: &Path) -> std::io::Result<Dir> {
    let path = home.join("vk");
    Dir::create_ambient_dir_all(&path, ambient_authority())?;
    Dir::open_ambient_dir(&path, ambient_authority())
}

/// Record that the allowance named `key` has `remaining` units.
fn record(store: &LedgerStore, key: &str, remaining: u32) -> Result<(), StoreError> {
    store.update(|ledger| {
        ledger.allowances.insert(
            key.to_owned(),
            Allowance {
                remaining: Some(remaining),
                ..Allowance::default()
            },
        );
    })
}

/// The remaining count recorded for `key`.
fn remaining(store: &LedgerStore, key: &str) -> Result<Option<u32>, StoreError> {
    store.update(|ledger| ledger.allowances.get(key).and_then(|found| found.remaining))
}

/// Check the two observable promises of a rejected, unreadable ledger.
fn assert_unreadable_ledger(result: Result<(), StoreError>, actual: &str, expected: &str) {
    assert_eq!(
        result,
        Err(StoreError::Unreadable),
        "a ledger that cannot be interpreted admits nothing"
    );
    assert_eq!(
        actual, expected,
        "what other processes may have spent is not discarded"
    );
}

#[rstest]
#[case::xdg(&[("XDG_STATE_HOME", "/state"), ("HOME", "/home/u")], Some("/state/vk"))]
#[case::home(&[("HOME", "/home/u")], Some("/home/u/.local/state/vk"))]
#[case::empty_xdg(&[("XDG_STATE_HOME", ""), ("HOME", "/home/u")], Some("/home/u/.local/state/vk"))]
#[case::nowhere(&[], None)]
fn the_ledger_lives_in_the_state_directory(
    #[case] variables: &[(&str, &str)],
    #[case] expected: Option<&str>,
) {
    let env = variables
        .iter()
        .fold(MapEnv::new(), |env, (key, value)| env.with_var(*key, value));
    let store = LedgerStore::locate(&env);
    assert_eq!(
        store.directory,
        expected.map(PathBuf::from),
        "unexpected ledger directory for {variables:?}"
    );
}

#[test]
fn without_a_state_directory_nothing_can_be_admitted() {
    let store = LedgerStore::locate(&MapEnv::new());
    assert_eq!(
        store.update(|_| ()),
        Err(StoreError::NoStateDirectory),
        "a ledger that cannot be located is unavailable, not empty"
    );
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn a_first_update_starts_from_an_empty_ledger(state_home: StateHome) -> TestResult {
    let home = state_home?;
    let store = store_in(home.path());
    let seen = store
        .update(|ledger| ledger.clone())
        .expect("a missing ledger is an empty one");
    assert_eq!(seen, Ledger::default(), "nothing has been recorded yet");
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn what_one_handle_writes_another_reads(state_home: StateHome) -> TestResult {
    let home = state_home?;
    record(&store_in(home.path()), "bucket", 4321)?;
    assert_eq!(
        remaining(&store_in(home.path()), "bucket")?,
        Some(4321),
        "processes sharing a state directory share one ledger"
    );
    let directory = vk_directory(home.path())?;
    assert!(
        directory.exists(LEDGER_FILE) && !directory.exists(format!("{LEDGER_FILE}.tmp")),
        "the ledger is replaced whole, leaving no temporary file"
    );
    Ok(())
}

#[rstest]
#[case::not_json("not a ledger")]
#[case::wrong_shape(r#"{"version":1,"allowances":[]}"#)]
#[case::other_version(r#"{"version":2,"allowances":{}}"#)]
#[case::truncated(r#"{"version":1,"allowa"#)]
fn an_unreadable_ledger_is_unavailable_and_left_alone(
    state_home: StateHome,
    #[case] contents: &str,
) -> TestResult {
    let home = state_home?;
    let directory = vk_directory(home.path())?;
    directory.write(LEDGER_FILE, contents)?;
    let store = store_in(home.path());
    let result = record(&store, "bucket", 1);
    let actual = directory.read_to_string(LEDGER_FILE)?;
    assert_unreadable_ledger(result, &actual, contents);
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn an_oversized_ledger_is_not_read(state_home: StateHome) -> TestResult {
    let home = state_home?;
    let directory = vk_directory(home.path())?;
    directory
        .write(LEDGER_FILE, " ".repeat(300 * 1024))
        .expect("write an oversized file");
    assert_eq!(
        store_in(home.path()).update(|_| ()),
        Err(StoreError::Unreadable),
        "a file far larger than any ledger is refused before it is read"
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn a_lock_held_elsewhere_makes_the_ledger_unavailable(state_home: StateHome) -> TestResult {
    let home = state_home?;
    let store = store_in(home.path());
    record(&store, "bucket", 10)?;
    let directory = vk_directory(home.path())?;
    let file = directory
        .open(LOCK_FILE)
        .expect("a finished update leaves the lock file, unlocked");
    let mut holder = fd_lock::RwLock::new(file);
    let held = holder
        .try_write()
        .expect("hold the lock as another process would");

    assert_eq!(
        record(&store, "bucket", 99),
        Err(StoreError::Locked),
        "a live holder defers this process, however long it has held the lock"
    );

    drop(held);
    assert_eq!(
        remaining(&store, "bucket")?,
        Some(10),
        "nothing was written while the lock was held, and the ledger works again"
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn a_lock_file_left_by_a_dead_process_holds_nothing(state_home: StateHome) -> TestResult {
    let home = state_home?;
    let store = store_in(home.path());
    let directory = vk_directory(home.path())?;
    // A process that dies leaves the file, but the kernel drops its lock.
    directory
        .write(LOCK_FILE, "")
        .expect("leave a lock file behind as a crash would");

    assert_eq!(
        record(&store, "bucket", 7),
        Ok(()),
        "a crash does not stop every later watch"
    );
    assert_eq!(remaining(&store, "bucket")?, Some(7), "the update was kept");
    Ok(())
}

/// A busy store can defer a writer before running its closure. Bound the
/// test's patience across a worker's whole batch, preserving every other error.
fn increment_batch(store: &LedgerStore) -> Result<(), StoreError> {
    let mut deferrals = 0;
    let mut completed = 0;
    while completed < 25 {
        let result = store.update(|ledger| {
            let allowance = ledger.allowances.entry("bucket".to_owned()).or_default();
            allowance.remaining = allowance.remaining.map(|count| count + 1);
        });
        match result {
            Ok(()) => completed += 1,
            Err(StoreError::Locked) if deferrals < 50 => deferrals += 1,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn concurrent_updates_are_not_lost(state_home: StateHome) -> TestResult {
    let home = state_home?;
    let path = home.path().to_path_buf();
    record(&store_in(&path), "bucket", 0)?;
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let worker_path = path.clone();
            std::thread::spawn(move || increment_batch(&store_in(&worker_path)))
        })
        .collect();
    for worker in workers {
        worker
            .join()
            .expect("worker finishes")
            .expect("all 25 updates must commit within the contention budget");
    }
    assert_eq!(
        remaining(&store_in(&path), "bucket")?,
        Some(100),
        "every read-modify-write saw the one before it"
    );
    Ok(())
}
