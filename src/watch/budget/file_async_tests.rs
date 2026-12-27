//! Runtime scheduling and cancellation tests for the file budget.

use std::time::Duration;

use cap_std::{
    ambient_authority,
    fs::{Dir, File},
};
use chrono::{DateTime, Utc};
use ortho_config::MapEnv;
use rstest::{fixture, rstest};
use tempfile::TempDir;
use tokio::sync::Notify;

use super::{FileBudget, Reserves};
use crate::watch::{
    budget::{Account, Bucket, Budget, DeferralReason, Family, LedgerStore, RateReport},
    clock::{Clock, fake::FakeClock},
    telemetry::recorded,
};

const REST: Bucket = Bucket {
    account: Account::Installation(7),
    family: Family::Rest,
};

#[fixture]
fn state_home() -> TempDir {
    TempDir::new().expect("create temporary state home")
}

fn store_in(home: &TempDir) -> LedgerStore {
    let path = home.path().to_str().expect("temporary path is UTF-8");
    LedgerStore::locate(&MapEnv::new().with_var("XDG_STATE_HOME", path))
}

fn budget<C: Clock>(store: LedgerStore, clock: &C) -> FileBudget<'_, C> {
    FileBudget::new(
        store,
        clock,
        ("api.github.com", "6169914"),
        Reserves {
            rest: 100,
            graphql: 0,
        },
    )
}

/// Pause a busy retry until the competing settlement has finished.
struct CoordinatedClock {
    clock: FakeClock,
    wait_started: Notify,
    settled: Notify,
}

impl CoordinatedClock {
    fn new() -> Self {
        Self {
            clock: FakeClock::new(),
            wait_started: Notify::new(),
            settled: Notify::new(),
        }
    }
}

impl Clock for CoordinatedClock {
    fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    fn elapsed(&self) -> Duration {
        self.clock.elapsed()
    }

    async fn sleep(&self, duration: Duration) {
        self.clock.advance(duration);
        self.wait_started.notify_one();
        self.settled.notified().await;
    }

    fn jitter(&self, low: Duration, high: Duration) -> Duration {
        self.clock.jitter(low, high)
    }
}

fn lock_file(home: &TempDir) -> File {
    Dir::open_ambient_dir(home.path().join("vk"), ambient_authority())
        .expect("open ledger directory")
        .open("watch-ledger.lock")
        .expect("open ledger lock")
}

fn reporting(remaining: u32) -> RateReport {
    RateReport {
        points: None,
        limit: Some(5000),
        remaining: Some(remaining),
        reset_at: DateTime::<Utc>::from_timestamp(3600, 0),
        pause: None,
    }
}

/// A contended update must leave the current-thread runtime able to poll a
/// separate future before the lock holder releases it.
#[rstest]
#[tokio::test(flavor = "current_thread")]
async fn a_contended_ledger_does_not_block_other_futures(state_home: TempDir) {
    let store = store_in(&state_home);
    store.update(|_| ()).expect("create ledger and lock file");
    let mut lock = fd_lock::RwLock::new(lock_file(&state_home));
    let held = lock.try_write().expect("hold ledger lock");
    let clock = FakeClock::new();
    let budget = budget(store, &clock);
    let mut admission = budget.reserve(REST);

    tokio::select! {
        biased;
        outcome = &mut admission => panic!("admission completed while lock was held: {outcome:?}"),
        () = async {} => {}
    }

    drop(held);
    admission
        .await
        .expect("admission succeeds after lock release");
}

/// Dropping a caller after dispatch cannot erase the worker's reservation.
/// Its lease eventually expires as spent.
#[rstest]
#[tokio::test(flavor = "current_thread")]
async fn a_cancelled_admission_leaves_a_charged_lease(state_home: TempDir) {
    let store = store_in(&state_home);
    let clock = FakeClock::new();
    let budget = budget(store.clone(), &clock);
    let probe = budget.reserve(REST).await.expect("admit first probe");
    budget.settle(probe, Some(&reporting(101))).await;

    let mut lock = fd_lock::RwLock::new(lock_file(&state_home));
    let held = lock.try_write().expect("hold ledger lock");
    let mut admission = budget.reserve(REST);
    tokio::select! {
        biased;
        outcome = &mut admission => panic!("admission completed while lock was held: {outcome:?}"),
        () = async {} => {}
    }
    drop(admission);
    drop(held);

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let leases = store
                .peek(|ledger| {
                    ledger
                        .allowances
                        .values()
                        .map(|allowance| allowance.leases.len())
                        .sum::<usize>()
                })
                .expect("read reservation written by worker");
            if leases == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancelled admission worker finishes");
    clock.advance(Duration::from_secs(46));
    let deferred = budget
        .reserve(REST)
        .await
        .expect_err("abandoned cost is charged");
    assert_eq!(
        deferred.reason,
        DeferralReason::Reserve,
        "expired lease spends the last unit above reserve"
    );
}

/// Separate budget handles can have the same process ID and initial state.
#[rstest]
#[tokio::test]
async fn budget_handles_mint_distinct_lease_ids(state_home: TempDir) {
    let store = store_in(&state_home);
    let clock = FakeClock::new();
    let probe_budget = budget(store.clone(), &clock);
    let probe = probe_budget.reserve(REST).await.expect("admit first probe");
    probe_budget.settle(probe, Some(&reporting(5000))).await;
    let first = budget(store.clone(), &clock)
        .reserve(REST)
        .await
        .expect("first reservation");
    let second = budget(store.clone(), &clock)
        .reserve(REST)
        .await
        .expect("second reservation");
    assert_ne!(
        first.lease_id, second.lease_id,
        "two budget handles must not alias the same lease"
    );
    let leases = store
        .peek(|ledger| {
            ledger
                .allowances
                .values()
                .flat_map(|allowance| &allowance.leases)
                .count()
        })
        .expect("read leases");
    assert_eq!(leases, 2, "both distinct reservations remain in the ledger");
}

/// Settlement yields while the lock is held, then applies the report before
/// another admission observes the allowance.
#[rstest]
#[tokio::test(flavor = "current_thread")]
async fn settlement_yields_and_commits_before_following_admission(state_home: TempDir) {
    let store = store_in(&state_home);
    let clock = FakeClock::new();
    let budget = budget(store, &clock);
    let reservation = budget.reserve(REST).await.expect("admit request");
    let mut lock = fd_lock::RwLock::new(lock_file(&state_home));
    let held = lock.try_write().expect("hold ledger lock");
    let report = reporting(100);
    let mut settlement = budget.settle(reservation, Some(&report));
    tokio::select! {
        biased;
        () = &mut settlement => panic!("settlement finished while lock was held"),
        () = async {} => {}
    }
    drop(held);
    settlement.await;
    let deferred = budget
        .reserve(REST)
        .await
        .expect_err("settled report preserves reserve");
    assert_eq!(
        deferred.reason,
        DeferralReason::Reserve,
        "next admission must observe settlement"
    );
}

/// Count the one busy wait while a competing settlement completes, without
/// assuming which blocking worker the runtime will schedule first.
#[rstest]
#[tokio::test]
async fn each_busy_wait_is_counted_until_the_request_is_admitted(state_home: TempDir) {
    let clock = CoordinatedClock::new();
    let budget = budget(store_in(&state_home), &clock);
    let probe = budget.reserve(REST).await.expect("admit first probe");

    let (waited, ()) = tokio::join!(
        recorded("vk.watch.budget.busy_waits.total", || async {
            assert!(
                budget.reserve(REST).await.is_ok(),
                "admitted once the probe reports"
            );
        }),
        async {
            clock.wait_started.notified().await;
            budget.settle(probe, Some(&reporting(4000))).await;
            clock.settled.notify_one();
        },
    );

    assert_eq!(waited, [(vec![], 1)], "one wait, then admission");
}

/// Wall time can advance while the admission is queued or waiting for the lock.
#[rstest]
#[case::insufficient_margin(16)]
#[case::expired(46)]
#[tokio::test(flavor = "current_thread")]
async fn delayed_admission_must_cover_the_request(state_home: TempDir, #[case] delay: u64) {
    let store = store_in(&state_home);
    store.update(|_| ()).expect("initialize the lock file");
    let mut lock = fd_lock::RwLock::new(lock_file(&state_home));
    let held = lock.try_write().expect("hold the admission lock");
    let clock = FakeClock::new();
    let budget = budget(store, &clock);
    let admission = budget.try_reserve(REST);
    tokio::pin!(admission);
    tokio::select! {
        biased;
        outcome = &mut admission => panic!("admission bypassed the held lock: {outcome:?}"),
        () = async {} => {}
    }
    clock.advance(Duration::from_secs(delay));
    drop(held);
    let refusal = admission
        .await
        .expect_err("stale lease must not authorize a request");
    assert_eq!(
        refusal.reason,
        DeferralReason::Busy,
        "use the bounded busy retry"
    );
}
