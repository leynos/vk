//! Tests for admission against the ledger file.

use std::time::Duration;

use chrono::{DateTime, Utc};
use ortho_config::MapEnv;
use rstest::{fixture, rstest};
use tempfile::TempDir;

use super::{FileBudget, Reserves};
use crate::watch::budget::{
    Account, Bucket, Budget, Deferral, DeferralReason, Family, LedgerStore, Pause, RateReport,
    Reservation,
};
use crate::watch::clock::Clock;
use crate::watch::clock::fake::FakeClock;
use crate::watch::telemetry::recorded;

/// Reserves used throughout: 100 REST calls and 50 GraphQL points.
const RESERVES: Reserves = Reserves {
    rest: 100,
    graphql: 50,
};
/// REST requests of installation 7.
const REST: Bucket = Bucket {
    account: Account::Installation(7),
    family: Family::Rest,
};
/// GraphQL requests of installation 7.
const GRAPHQL: Bucket = Bucket {
    account: Account::Installation(7),
    family: Family::Graphql,
};

/// A state home that is removed when the test ends.
#[fixture]
fn state_home() -> TempDir {
    TempDir::new().expect("create temporary state home")
}

/// A budget for the App `6169914` on `api.github.com`, as one process sees it.
fn budget<'a>(state_home: &TempDir, clock: &'a FakeClock) -> FileBudget<'a, FakeClock> {
    budget_for(state_home, clock, "6169914")
}

/// A budget for `app_id` sharing the ledger under `state_home`.
fn budget_for<'a>(
    state_home: &TempDir,
    clock: &'a FakeClock,
    app_id: &str,
) -> FileBudget<'a, FakeClock> {
    let home = state_home.path().to_str().expect("temporary path is UTF-8");
    let store = LedgerStore::locate(&MapEnv::new().with_var("XDG_STATE_HOME", home));
    FileBudget::new(store, clock, ("api.github.com", app_id), RESERVES)
}

/// A response reporting `remaining` in a window that ends an hour after the
/// fake clock's epoch.
fn reporting(remaining: u32) -> RateReport {
    RateReport {
        limit: Some(5000),
        remaining: Some(remaining),
        reset_at: DateTime::<Utc>::from_timestamp(3600, 0),
        pause: None,
    }
}

/// Reserve against `bucket`, panicking if the request is deferred.
async fn admitted(budget: &FileBudget<'_, FakeClock>, bucket: Bucket) -> Reservation {
    budget
        .reserve(bucket)
        .await
        .expect("the request is admitted")
}

/// Send one request against `bucket` that is answered with `report`.
async fn answered(budget: &FileBudget<'_, FakeClock>, bucket: Bucket, report: &RateReport) {
    let reservation = admitted(budget, bucket).await;
    budget.settle(reservation, Some(report));
}

/// Why a reservation against `bucket` is deferred, if it is.
async fn deferral(budget: &FileBudget<'_, FakeClock>, bucket: Bucket) -> Option<DeferralReason> {
    budget
        .reserve(bucket)
        .await
        .err()
        .map(|deferral| deferral.reason)
}

#[rstest]
#[tokio::test]
async fn a_second_process_cannot_spend_what_the_first_reserved(state_home: TempDir) {
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    let second = budget(&state_home, &clock);
    answered(&first, REST, &reporting(101)).await;

    let held = admitted(&first, REST).await;

    assert_eq!(
        deferral(&second, REST).await,
        Some(DeferralReason::Reserve),
        "one unit above the reserve cannot be reserved twice"
    );
    first.settle(held, Some(&reporting(100)));
    assert_eq!(
        deferral(&second, REST).await,
        Some(DeferralReason::Reserve),
        "the unit was spent, so the reserve is all that is left"
    );
}

#[rstest]
#[tokio::test]
async fn the_reserve_lifts_when_the_window_resets(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    answered(&budget, REST, &reporting(100)).await;
    let refused = budget.reserve(REST).await;
    assert_eq!(
        refused,
        Err(Deferral {
            reason: DeferralReason::Reserve,
            until: DateTime::<Utc>::from_timestamp(3600, 0),
        }),
        "the deferral says when the window resets"
    );

    clock.advance(Duration::from_secs(3600));

    assert_eq!(
        deferral(&budget, REST).await,
        None,
        "after the reset a request may find out what the new window holds"
    );
}

#[rstest]
#[tokio::test]
async fn families_accounts_and_apps_are_separate_allowances(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    answered(&budget, REST, &reporting(0)).await;
    assert_eq!(
        deferral(&budget, REST).await,
        Some(DeferralReason::Reserve),
        "the REST allowance of installation 7 is exhausted"
    );

    let app = Bucket {
        account: Account::App,
        ..REST
    };
    let other_installation = Bucket {
        account: Account::Installation(8),
        ..REST
    };
    for bucket in [GRAPHQL, app, other_installation] {
        let reservation = admitted(&budget, bucket).await;
        budget.settle(reservation, Some(&reporting(4000)));
    }
    let other_app = budget_for(&state_home, &clock, "42");
    assert_eq!(
        deferral(&other_app, REST).await,
        None,
        "another App has its own allowance for the same installation number"
    );
}

#[rstest]
#[tokio::test]
async fn each_family_keeps_its_own_reserve(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    answered(&budget, REST, &reporting(80)).await;
    answered(&budget, GRAPHQL, &reporting(80)).await;
    assert_eq!(
        (
            deferral(&budget, REST).await,
            deferral(&budget, GRAPHQL).await
        ),
        (Some(DeferralReason::Reserve), None),
        "80 is below the REST reserve of 100 and above the GraphQL reserve of 50"
    );
}

#[rstest]
#[case::retry_after(Pause::For(Duration::from_secs(90)), 89, 90)]
#[case::until_reset(Pause::UntilReset, 3599, 3600)]
#[case::unspecified(Pause::Unspecified, 59, 60)]
#[tokio::test]
async fn a_pause_github_asks_for_is_shared_until_it_ends(
    state_home: TempDir,
    #[case] pause: Pause,
    #[case] still_paused_at: u64,
    #[case] resumed_at: u64,
) {
    let clock = FakeClock::new();
    let limited = budget(&state_home, &clock);
    let other_process = budget(&state_home, &clock);
    let report = RateReport {
        pause: Some(pause),
        ..reporting(3000)
    };
    answered(&limited, REST, &report).await;

    clock.advance(Duration::from_secs(still_paused_at));
    assert_eq!(
        deferral(&other_process, REST).await,
        Some(DeferralReason::Cooldown),
        "a process that never saw the limit honours it at {still_paused_at}s"
    );

    clock.advance(Duration::from_secs(resumed_at - still_paused_at));
    assert_eq!(
        deferral(&other_process, REST).await,
        None,
        "the pause ends at {resumed_at}s"
    );
}

#[rstest]
#[tokio::test]
async fn a_request_waits_briefly_for_one_in_flight(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    // Nothing is known yet, so the first request probes alone.
    let probe = admitted(&budget, REST).await;

    let waited = budget.reserve(REST).await;

    assert_eq!(
        waited.map_err(|deferral| deferral.reason),
        Err(DeferralReason::Busy),
        "a probe that never returns defers the request"
    );
    assert_eq!(
        clock.elapsed(),
        Duration::from_millis(800),
        "eight short waits, not one long one"
    );
    budget.settle(probe, Some(&reporting(4000)));
    assert_eq!(
        deferral(&budget, REST).await,
        None,
        "once the probe reports, requests flow"
    );
}

#[rstest]
#[tokio::test]
async fn a_crashed_process_holds_nothing_back_for_long(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    answered(&budget, REST, &reporting(101)).await;
    // This reservation is never settled, as if its process had died.
    drop(admitted(&budget, REST).await);

    clock.advance(Duration::from_secs(46));

    assert_eq!(
        deferral(&budget, REST).await,
        Some(DeferralReason::Reserve),
        "the abandoned request stays charged, which leaves only the reserve"
    );
}

#[rstest]
#[tokio::test]
async fn a_damaged_ledger_defers_every_request(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    answered(&budget, REST, &reporting(4000)).await;
    let ledger = state_home.path().join("vk").join("watch-ledger.json");
    crate::fs_access::write_string(&ledger, "damaged").expect("damage the ledger");

    assert_eq!(
        budget.reserve(REST).await,
        Err(Deferral {
            reason: DeferralReason::LedgerUnavailable,
            until: None,
        }),
        "without a ledger nothing is sent; polling is never unrestricted"
    );
}

#[rstest]
#[tokio::test]
async fn the_ledger_holds_no_credential_or_repository(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    answered(&budget, REST, &reporting(4000)).await;
    let held = admitted(&budget, GRAPHQL).await;

    let ledger = state_home.path().join("vk").join("watch-ledger.json");
    let text = crate::fs_access::read_to_string(&ledger).expect("read the ledger");
    let document: serde_json::Value = serde_json::from_str(&text).expect("the ledger is JSON");
    let keys: Vec<&str> = document
        .get("allowances")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|allowances| allowances.keys().map(String::as_str))
        .collect();
    assert_eq!(
        keys,
        [
            "api.github.com|6169914|7|graphql",
            "api.github.com|6169914|7|rest"
        ],
        "allowances are keyed by host, App, installation, and family only"
    );
    budget.settle(held, None);
}

#[rstest]
#[tokio::test]
async fn each_busy_wait_is_counted_until_the_request_is_admitted(state_home: TempDir) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    let probe = admitted(&budget, REST).await;

    let (waited, ()) = tokio::join!(
        recorded("vk.watch.budget.busy_waits.total", || async {
            assert!(
                budget.reserve(REST).await.is_ok(),
                "admitted once the probe reports"
            );
        }),
        async {
            // The first wait yields; the probe reports while it lasts.
            tokio::task::yield_now().await;
            budget.settle(probe, Some(&reporting(4000)));
        },
    );

    assert_eq!(waited, [(vec![], 1)], "one wait, then admission");
}

#[rstest]
#[case::kept(false, "recorded")]
#[case::lost(true, "ledger_unavailable")]
#[tokio::test]
async fn a_cooldown_is_counted_by_whether_the_ledger_kept_it(
    state_home: TempDir,
    #[case] is_ledger_damaged: bool,
    #[case] outcome: &str,
) {
    let clock = FakeClock::new();
    let budget = budget(&state_home, &clock);
    let held = admitted(&budget, REST).await;
    if is_ledger_damaged {
        let ledger = state_home.path().join("vk").join("watch-ledger.json");
        crate::fs_access::write_string(&ledger, "damaged").expect("damage the ledger");
    }
    let limited = RateReport {
        pause: Some(Pause::For(Duration::from_secs(30))),
        ..reporting(4000)
    };

    let counted = recorded("vk.watch.budget.cooldowns.total", || async {
        budget.settle(held, Some(&limited));
    })
    .await;

    assert_eq!(
        counted,
        [(vec![format!("outcome={outcome}")], 1)],
        "a cooldown is counted once, by whether the ledger kept it"
    );
}

#[rstest]
fn response_observation_tracks_the_injected_clock(state_home: TempDir) {
    let clock = FakeClock::new();
    clock.advance(Duration::from_secs(100));
    let allowance = budget(&state_home, &clock);
    for seconds in [100, 110] {
        assert_eq!(
            allowance.observed_at(),
            std::time::UNIX_EPOCH + Duration::from_secs(seconds),
            "the observation must follow the ledger clock at {seconds} seconds"
        );
        clock.advance(Duration::from_secs(10));
    }
}
