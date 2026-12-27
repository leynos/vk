//! Tests for the admission rules of the quota ledger.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use proptest::prelude::*;
use rstest::rstest;

use super::{Allowance, Deferral, DeferralReason, Lease, LeaseReceipt, Ledger, Observed, Policy};

/// Policy used throughout: keep 100 units back, four requests at once.
const POLICY: Policy = Policy {
    reserve: 100,
    max_in_flight: 4,
};

/// A moment `seconds` after the epoch.
fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::<Utc>::UNIX_EPOCH + ChronoDuration::seconds(seconds)
}

/// A one-unit reservation named `id` that is abandoned at `expires`.
fn lease(id: &str, expires: i64) -> Lease {
    Lease {
        id: id.to_owned(),
        cost: 1,
        expires_at: at(expires),
    }
}

/// Receipt for a one-unit reservation made by these tests.
fn receipt(id: &str) -> LeaseReceipt<'_> {
    LeaseReceipt {
        id,
        cost: 1,
        charged_window: Some(at(3600)),
    }
}

/// A response reporting `remaining` of 5,000 in the window ending at 3,600.
fn reported(remaining: u32) -> Observed {
    Observed {
        points: None,
        limit: Some(5000),
        remaining: Some(remaining),
        reset_at: Some(at(3600)),
        cooldown_until: None,
    }
}

/// An allowance that has seen `remaining` in the window ending at 3,600.
fn known(remaining: u32) -> Allowance {
    let mut allowance = Allowance::default();
    allowance
        .admit(lease("probe", 30), at(0), POLICY)
        .expect("an unknown allowance admits one probe");
    allowance.settle(&receipt("probe"), Some(&reported(remaining)), at(0));
    allowance
}

#[test]
fn an_unknown_allowance_admits_one_probe_and_holds_the_rest() {
    let mut allowance = Allowance::default();
    assert_eq!(
        allowance.admit(lease("a", 30), at(0), POLICY),
        Ok(()),
        "one request may find out what the allowance is"
    );
    assert_eq!(
        allowance.admit(lease("b", 30), at(1), POLICY),
        Err(Deferral {
            reason: DeferralReason::Busy,
            until: Some(at(30))
        }),
        "the rest wait for what the probe learns"
    );
}

#[rstest]
#[case::well_above(4000, Ok(()))]
#[case::one_spare(101, Ok(()))]
#[case::at_the_reserve(100, Err(DeferralReason::Reserve))]
#[case::exhausted(0, Err(DeferralReason::Reserve))]
fn the_reserve_is_never_spent(
    #[case] remaining: u32,
    #[case] expected: Result<(), DeferralReason>,
) {
    let mut allowance = known(remaining);
    let admitted = allowance
        .admit(lease("a", 30), at(1), POLICY)
        .map_err(|refused| {
            assert_eq!(
                refused.until,
                Some(at(3600)),
                "the reserve can only be asked about again after the reset"
            );
            refused.reason
        });
    assert_eq!(admitted, expected, "unexpected admission at {remaining}");
}

#[test]
fn requests_in_flight_count_against_the_allowance() {
    let mut allowance = known(101);
    assert_eq!(
        allowance.admit(lease("a", 30), at(1), POLICY),
        Ok(()),
        "101 is one unit above the reserve"
    );
    assert_eq!(
        allowance
            .admit(lease("b", 30), at(1), POLICY)
            .map_err(|refused| refused.reason),
        Err(DeferralReason::Reserve),
        "two processes cannot spend the same unit"
    );
}

#[test]
fn at_most_four_requests_are_in_flight() {
    let mut allowance = known(4000);
    for id in ["a", "b", "c", "d"] {
        allowance
            .admit(lease(id, 30), at(1), POLICY)
            .expect("the first four are admitted");
    }
    assert_eq!(
        allowance.admit(lease("e", 40), at(1), POLICY),
        Err(Deferral {
            reason: DeferralReason::Busy,
            until: Some(at(30))
        }),
        "a fifth waits for one of the four"
    );
}

/// A count reported in the window already known is trusted only when it is
/// lower than the estimate, which has this request taken off.
#[rstest]
#[case::a_larger_count_is_not_believed(4500, 2999, "the lower count, less this request, stands")]
#[case::a_lower_count_replaces_the_estimate(1200, 1200, "other clients spent the allowance too")]
fn a_count_in_the_same_window_is_believed_only_when_lower(
    #[case] reported_remaining: u32,
    #[case] expected: u32,
    #[case] why: &str,
) {
    let mut allowance = known(3000);
    allowance
        .admit(lease("a", 30), at(1), POLICY)
        .expect("admitted");
    allowance.settle(&receipt("a"), Some(&reported(reported_remaining)), at(2));
    assert_eq!(allowance.remaining, Some(expected), "{why}");
}

#[test]
fn a_later_window_starts_from_what_it_reports() {
    let mut allowance = known(150);
    allowance
        .admit(lease("a", 30), at(1), POLICY)
        .expect("admitted");
    let next_window = Observed {
        reset_at: Some(at(7200)),
        ..reported(4999)
    };
    allowance.settle(&receipt("a"), Some(&next_window), at(2));
    assert_eq!(
        (allowance.remaining, allowance.reset_at),
        (Some(4999), Some(at(7200))),
        "a response from a newer window replaces the old estimate"
    );
}

#[test]
fn a_reset_makes_the_allowance_unknown_again() {
    let mut allowance = known(0);
    assert_eq!(
        allowance.admit(lease("a", 3700), at(3600), POLICY),
        Ok(()),
        "after the reset one request may probe"
    );
    assert_eq!(
        allowance
            .admit(lease("b", 3700), at(3600), POLICY)
            .map_err(|refused| refused.reason),
        Err(DeferralReason::Busy),
        "a reset does not release every waiting process at once"
    );
}

#[test]
fn a_request_without_a_response_stays_charged() {
    let mut allowance = known(3000);
    allowance
        .admit(lease("a", 30), at(1), POLICY)
        .expect("admitted");
    allowance.settle(&receipt("a"), None, at(2));
    assert_eq!(
        (allowance.remaining, allowance.leases.len()),
        (Some(2999), 0),
        "GitHub may have counted a request whose response was lost"
    );
}

#[test]
fn an_abandoned_reservation_stays_charged_and_stops_blocking() {
    let mut allowance = known(3000);
    allowance
        .admit(lease("crashed", 30), at(1), POLICY)
        .expect("admitted");
    allowance
        .admit(lease("later", 90), at(60), POLICY)
        .expect("an expired reservation no longer counts as in flight");
    assert_eq!(
        (allowance.remaining, allowance.leases.len()),
        (Some(2999), 1),
        "the crashed process's request is assumed to have been sent"
    );
    allowance.settle(&receipt("crashed"), Some(&reported(2999)), at(61));
    assert_eq!(
        allowance.remaining,
        Some(2999),
        "a late settlement is not charged twice"
    );
}

#[test]
fn a_cooldown_refuses_every_request_until_it_ends() {
    let mut allowance = known(3000);
    allowance
        .admit(lease("a", 30), at(1), POLICY)
        .expect("admitted");
    let limited = Observed {
        cooldown_until: Some(at(120)),
        ..reported(2999)
    };
    allowance.settle(&receipt("a"), Some(&limited), at(2));
    assert_eq!(
        allowance.admit(lease("b", 60), at(30), POLICY),
        Err(Deferral {
            reason: DeferralReason::Cooldown,
            until: Some(at(120))
        }),
        "the pause GitHub asked for is shared by every process"
    );
    assert_eq!(
        allowance.admit(lease("b", 150), at(120), POLICY),
        Ok(()),
        "the cooldown ends when GitHub said it would"
    );
}

#[test]
fn a_count_without_a_window_is_not_kept() {
    let mut allowance = Allowance::default();
    allowance
        .admit(lease("a", 30), at(0), POLICY)
        .expect("admitted");
    let windowless = Observed {
        reset_at: None,
        ..reported(0)
    };
    allowance.settle(&receipt("a"), Some(&windowless), at(1));
    assert_eq!(
        allowance.remaining, None,
        "a count that could never expire would refuse requests for ever"
    );
}

#[test]
fn pruning_keeps_only_allowances_that_say_something() {
    let mut ledger = Ledger::default();
    ledger.allowances.insert("stale".to_owned(), known(3000));
    let mut busy = Allowance::default();
    busy.admit(lease("a", 7300), at(7200), POLICY)
        .expect("admitted");
    ledger.allowances.insert("busy".to_owned(), busy);

    ledger.prune(at(7200));

    assert_eq!(
        ledger.allowances.keys().collect::<Vec<_>>(),
        ["busy"],
        "a window that has reset with nothing in flight holds no information"
    );
}

/// One step of a generated history inside a single window.
#[derive(Debug, Clone)]
enum Step {
    /// A process asks to send a request.
    Admit,
    /// The oldest request in flight is answered with this remaining count.
    Answered(u32),
    /// The oldest request in flight gets no response.
    Lost,
    /// Time passes.
    Wait(i64),
}

/// A step, weighted so that histories mix admission with every ending.
fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        5 => Just(Step::Admit),
        3 => (0_u32..400).prop_map(Step::Answered),
        1 => Just(Step::Lost),
        1 => (1_i64..40).prop_map(Step::Wait),
    ]
}

proptest! {
    /// INV-reserve, INV-concurrency, INV-low-water: in one window, no
    /// history spends the reserve, exceeds the concurrency bound, or raises
    /// the estimate.
    #[test]
    fn no_history_spends_the_reserve_or_raises_the_estimate(
        start in 90_u32..400,
        steps in prop::collection::vec(step(), 1..60),
    ) {
        let mut allowance = known(start);
        let mut now = 1_i64;
        let mut next_id = 0_u32;
        for step in steps {
            let before = allowance.remaining;
            match step {
                Step::Admit => {
                    next_id += 1;
                    let granted = allowance
                        .admit(lease(&next_id.to_string(), now + 30), at(now), POLICY)
                        .is_ok();
                    let committed = allowance.leases.len();
                    let spare = allowance.remaining.unwrap_or(0);
                    prop_assert!(
                        !granted || spare >= POLICY.reserve + u32::try_from(committed).unwrap_or(u32::MAX),
                        "admitted with {} left and {} in flight", spare, committed
                    );
                }
                Step::Answered(remaining) => {
                    if let Some(oldest) = allowance.leases.first().map(|lease| lease.id.clone()) {
                        allowance.settle(&receipt(&oldest), Some(&reported(remaining)), at(now));
                    }
                }
                Step::Lost => {
                    if let Some(oldest) = allowance.leases.first().map(|lease| lease.id.clone()) {
                        allowance.settle(&receipt(&oldest), None, at(now));
                    }
                }
                Step::Wait(seconds) => now += seconds,
            }
            prop_assert!(
                allowance.leases.len() <= POLICY.max_in_flight,
                "{} requests in flight", allowance.leases.len()
            );
            prop_assert!(
                allowance.remaining <= before,
                "the estimate rose from {:?} to {:?}", before, allowance.remaining
            );
        }
    }
}

#[test]
fn pruning_bounds_idle_estimates_without_losing_live_state() {
    let mut ledger = Ledger::default();
    for index in 0..100 {
        ledger.allowances.insert(
            index.to_string(),
            Allowance {
                estimated_points: Some(6),
                ..Allowance::default()
            },
        );
    }
    let active = Allowance {
        remaining: Some(54),
        reset_at: Some(at(3600)),
        estimated_points: Some(6),
        leases: vec![lease("pending", 45)],
        ..Allowance::default()
    };
    ledger.allowances.insert("live".into(), active.clone());
    ledger.prune(at(1));
    assert_eq!(
        ledger.allowances.get("live"),
        Some(&active),
        "pruning must preserve live quota state"
    );
    assert_eq!(
        ledger.allowances.len(),
        65,
        "retain at most 64 idle estimates alongside active state"
    );
}
