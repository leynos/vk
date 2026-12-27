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
fn state_home() -> std::io::Result<TempDir> {
    TempDir::new()
}

/// A budget for `app_id` sharing the ledger under `state_home`.
fn budget<'a>(
    state_home: &TempDir,
    clock: &'a FakeClock,
    app_id: &str,
) -> FileBudget<'a, FakeClock> {
    let store = LedgerStore::locate(&MapEnv::new().with_var("XDG_STATE_HOME", state_home.path()));
    let reserves = Reserves {
        rest: 0,
        graphql: 0,
    };
    FileBudget::new(store, clock, ("api.github.com", app_id), reserves)
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn a_finding_is_shared_for_an_hour_and_then_forgotten(
    state_home: std::io::Result<TempDir>,
) -> Result<(), Box<dyn std::error::Error>> {
    let home = state_home?;
    let clock = FakeClock::new();
    let finder = budget(&home, &clock, "6169914");
    let other_process = budget(&home, &clock, "6169914");
    assert!(
        other_process.is_known_disabled(7) == Ok(false),
        "nothing is known before anything was found"
    );

    finder.note_disabled(7).expect("record the finding");

    clock.advance(Duration::from_secs(3599));
    assert!(
        other_process.is_known_disabled(7) == Ok(true),
        "another process does not ask again within the hour"
    );
    clock.advance(Duration::from_secs(1));
    assert!(
        other_process.is_known_disabled(7) == Ok(false),
        "after an hour the account may have been enrolled"
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn a_finding_is_about_one_installation_of_one_app(
    state_home: std::io::Result<TempDir>,
) -> Result<(), Box<dyn std::error::Error>> {
    let home = state_home?;
    let clock = FakeClock::new();
    budget(&home, &clock, "6169914")
        .note_disabled(7)
        .expect("record the finding");

    assert!(
        budget(&home, &clock, "6169914").is_known_disabled(8) == Ok(false),
        "another installation is another account"
    );
    assert!(
        budget(&home, &clock, "42").is_known_disabled(7) == Ok(false),
        "installation numbers are only unique within an App"
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn an_unreadable_ledger_is_reported_and_left_alone(
    state_home: std::io::Result<TempDir>,
) -> Result<(), Box<dyn std::error::Error>> {
    let home = state_home?;
    let clock = FakeClock::new();
    let budget = budget(&home, &clock, "6169914");
    budget.note_disabled(7).expect("record the finding");
    let ledger = home.path().join("vk").join("watch-ledger.json");
    crate::fs_access::write_string(&ledger, "damaged").expect("damage the ledger");

    assert_eq!(
        (budget.is_known_disabled(7), budget.note_disabled(7)),
        (Err(StoreError::Unreadable), Err(StoreError::Unreadable)),
        "a ledger that cannot be read is reported, not taken to know nothing"
    );
    assert_eq!(
        crate::fs_access::read_to_string(&ledger).expect("read the ledger"),
        "damaged",
        "a damaged ledger is left for a person to look at"
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate; assertions check behaviour"
)]
#[rstest]
fn asking_neither_locks_nor_writes_the_ledger(
    state_home: std::io::Result<TempDir>,
) -> Result<(), Box<dyn std::error::Error>> {
    let home = state_home?;
    let clock = FakeClock::new();
    let budget = budget(&home, &clock, "6169914");
    budget.note_disabled(7).expect("record the finding");
    let directory = Dir::open_ambient_dir(home.path().join("vk"), ambient_authority())
        .expect("open the state directory");
    let before = directory.read_to_string("watch-ledger.json").ok();
    directory
        .remove_file("watch-ledger.lock")
        .expect("remove the lock file");

    let is_disabled = budget.is_known_disabled(7);

    assert_eq!(
        (
            is_disabled,
            directory.exists("watch-ledger.lock"),
            directory.read_to_string("watch-ledger.json").ok(),
        ),
        (Ok(true), false, before),
        "a query reads the finding without taking the lock or rewriting the ledger"
    );
    Ok(())
}
