//! Tests for the remembered Event Streams finding.

use std::time::Duration;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use ortho_config::MapEnv;
use rstest::{fixture, rstest};
use tempfile::TempDir;

use super::StreamCapability;
use crate::watch::budget::{FileBudget, LedgerStore, Reserves, StoreError};
use crate::watch::clock::fake::FakeClock;

/// A state home that is removed when the test ends.
#[fixture]
fn state_home() -> TempDir {
    TempDir::new().expect("create temporary state home")
}

/// A budget for `app_id` sharing the ledger under `state_home`.
fn budget<'a>(
    state_home: &TempDir,
    clock: &'a FakeClock,
    app_id: &str,
) -> FileBudget<'a, FakeClock> {
    let home = state_home.path().to_str().expect("temporary path is UTF-8");
    let store = LedgerStore::locate(&MapEnv::new().with_var("XDG_STATE_HOME", home));
    let reserves = Reserves {
        rest: 0,
        graphql: 0,
    };
    FileBudget::new(store, clock, ("api.github.com", app_id), reserves)
}

#[rstest]
#[tokio::test]
async fn a_finding_is_shared_for_an_hour_and_then_forgotten(state_home: TempDir) {
    let clock = FakeClock::new();
    let finder = budget(&state_home, &clock, "6169914");
    let other_process = budget(&state_home, &clock, "6169914");
    assert!(
        other_process.is_known_disabled(7).await == Ok(false),
        "nothing is known before anything was found"
    );

    finder.note_disabled(7).await.expect("record the finding");

    clock.advance(Duration::from_secs(3599));
    assert!(
        other_process.is_known_disabled(7).await == Ok(true),
        "another process does not ask again within the hour"
    );
    clock.advance(Duration::from_secs(1));
    assert!(
        other_process.is_known_disabled(7).await == Ok(false),
        "after an hour the account may have been enrolled"
    );
}

#[rstest]
#[tokio::test]
async fn a_finding_is_about_one_installation_of_one_app(state_home: TempDir) {
    let clock = FakeClock::new();
    budget(&state_home, &clock, "6169914")
        .note_disabled(7)
        .await
        .expect("record the finding");

    assert!(
        budget(&state_home, &clock, "6169914")
            .is_known_disabled(8)
            .await
            == Ok(false),
        "another installation is another account"
    );
    assert!(
        budget(&state_home, &clock, "42").is_known_disabled(7).await == Ok(false),
        "installation numbers are only unique within an App"
    );
}

#[rstest]
#[tokio::test]
async fn an_unreadable_ledger_is_reported_and_left_alone(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock, "6169914");
    budget.note_disabled(7).await.expect("record the finding");
    let ledger = state_home.path().join("vk").join("watch-ledger.json");
    crate::fs_access::write_string(&ledger, "damaged").expect("damage the ledger");

    assert_eq!(
        (
            budget.is_known_disabled(7).await,
            budget.note_disabled(7).await
        ),
        (Err(StoreError::Unreadable), Err(StoreError::Unreadable)),
        "a ledger that cannot be read is reported, not taken to know nothing"
    );
    assert_eq!(
        crate::fs_access::read_to_string(&ledger).expect("read the ledger"),
        "damaged",
        "a damaged ledger is left for a person to look at"
    );
}

#[rstest]
#[tokio::test]
async fn asking_neither_locks_nor_writes_the_ledger(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock, "6169914");
    budget.note_disabled(7).await.expect("record the finding");
    let directory = Dir::open_ambient_dir(state_home.path().join("vk"), ambient_authority())
        .expect("open the state directory");
    let before = directory.read_to_string("watch-ledger.json").ok();
    directory
        .remove_file("watch-ledger.lock")
        .expect("remove the lock file");

    let is_disabled = budget.is_known_disabled(7).await;

    assert_eq!(
        (
            is_disabled,
            directory.exists("watch-ledger.lock"),
            directory.read_to_string("watch-ledger.json").ok(),
        ),
        (Ok(true), false, before),
        "a query reads the finding without taking the lock or rewriting the ledger"
    );
}

/// Stream capability reads and writes yield to other current-thread work.
#[rstest]
#[tokio::test(flavor = "current_thread")]
async fn capability_io_does_not_block_the_async_executor(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock, "6169914");
    budget
        .note_disabled(7)
        .await
        .expect("create ledger and lock file");
    let directory = Dir::open_ambient_dir(state_home.path().join("vk"), ambient_authority())
        .expect("open state directory");
    let mut lock = fd_lock::RwLock::new(
        directory
            .open("watch-ledger.lock")
            .expect("open ledger lock"),
    );
    let held = lock.try_write().expect("hold ledger lock");
    let mut write = budget.note_disabled(8);
    tokio::select! {
        biased;
        result = &mut write => panic!("capability write finished while locked: {result:?}"),
        () = async {} => {}
    }
    drop(held);
    write.await.expect("capability write finishes");

    let mut read = budget.is_known_disabled(8);
    tokio::select! {
        biased;
        result = &mut read => panic!("capability read completed on the executor: {result:?}"),
        () = async {} => {}
    }
    assert_eq!(
        read.await,
        Ok(true),
        "subsequent read sees the recorded refusal"
    );
}
