//! Tests for the remembered Event Streams finding.

use std::time::Duration;

use ortho_config::MapEnv;
use rstest::{fixture, rstest};
use tempfile::TempDir;

use super::StreamCapability;
use crate::watch::budget::{FileBudget, LedgerStore, Reserves};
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
fn a_finding_is_shared_for_an_hour_and_then_forgotten(state_home: TempDir) {
    let clock = FakeClock::new();
    let finder = budget(&state_home, &clock, "6169914");
    let other_process = budget(&state_home, &clock, "6169914");
    assert!(
        !other_process.is_known_disabled(7),
        "nothing is known before anything was found"
    );

    finder.note_disabled(7);

    clock.advance(Duration::from_secs(3599));
    assert!(
        other_process.is_known_disabled(7),
        "another process does not ask again within the hour"
    );
    clock.advance(Duration::from_secs(1));
    assert!(
        !other_process.is_known_disabled(7),
        "after an hour the account may have been enrolled"
    );
}

#[rstest]
fn a_finding_is_about_one_installation_of_one_app(state_home: TempDir) {
    let clock = FakeClock::new();
    budget(&state_home, &clock, "6169914").note_disabled(7);

    assert!(
        !budget(&state_home, &clock, "6169914").is_known_disabled(8),
        "another installation is another account"
    );
    assert!(
        !budget(&state_home, &clock, "42").is_known_disabled(7),
        "installation numbers are only unique within an App"
    );
}

#[rstest]
fn an_unreadable_ledger_knows_nothing(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock, "6169914");
    budget.note_disabled(7);
    let ledger = state_home.path().join("vk").join("watch-ledger.json");
    crate::fs_access::write_string(&ledger, "damaged").expect("damage the ledger");

    assert!(
        !budget.is_known_disabled(7),
        "a finding that cannot be read is not invented"
    );
    budget.note_disabled(7);
    assert_eq!(
        crate::fs_access::read_to_string(&ledger).expect("read the ledger"),
        "damaged",
        "a damaged ledger is left for a person to look at"
    );
}
