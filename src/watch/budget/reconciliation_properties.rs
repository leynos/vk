//! Generated retention and late-cost histories for the pure allowance model.
//!
//! Keep the finite file-adapter scenarios in `cost_tests` as integration coverage.

use super::*;
use proptest::prelude::*;

proptest! {
    #[test]
    fn expired_history_is_bounded_and_evicts_oldest(count in 65_usize..200) {
        let now = DateTime::<Utc>::UNIX_EPOCH;
        let mut allowance = Allowance::default();
        for index in 0..count {
            allowance.leases.push(Lease {
                id: format!("{index:04}"), cost: 1, expires_at: now,
            });
        }
        allowance.refresh(now);
        prop_assert_eq!(allowance.expired.len(), 64, "expired receipts must stay bounded");
        prop_assert!(!allowance.expired.contains_key("0000"), "oldest receipt must be evicted");
        prop_assert!(allowance.expired.contains_key(&format!("{:04}", count - 1)), "newest receipt must remain");
    }

    #[test]
    fn pruning_retains_live_state_and_bounds_idle_hints(count in 0_usize..200, cost in 1_u32..50) {
        let now = DateTime::<Utc>::UNIX_EPOCH;
        let live = Allowance { remaining: Some(1000), ..Allowance::default() };
        let mut ledger = Ledger::default();
        ledger.allowances.insert("live".to_owned(), live.clone());
        let held = Allowance { leases: vec![Lease { id: "live".to_owned(), cost, expires_at: now + chrono::Duration::seconds(10) }], ..Allowance::default() };
        ledger.allowances.insert("held".to_owned(), held.clone());
        for index in 0..count {
            ledger.allowances.insert(format!("idle-{index:04}"), Allowance {
                estimated_points: Some(cost), ..Allowance::default()
            });
        }
        ledger.prune(now);
        prop_assert_eq!(ledger.allowances.get("live"), Some(&live), "prune must preserve live balances");
        prop_assert_eq!(ledger.allowances.get("held"), Some(&held), "prune must preserve live reservations");
        prop_assert_eq!(ledger.allowances.len(), count.min(64) + 2, "idle hints have a separate retention budget");
    }

    #[test]
    fn ordered_receipts_settle_once_across_pruning(
        costs in prop::collection::vec((1_u32..30, 1_u32..60), 1..5),
        expired in any::<bool>(), reset in any::<bool>(), reverse in any::<bool>(),
    ) {
        let now = DateTime::<Utc>::UNIX_EPOCH;
        let settled_at = now + chrono::Duration::seconds(if expired { 2 } else { 0 });
        let leases: Vec<Lease> = costs.iter().enumerate().map(|(index, (admitted, _))| Lease {
            id: index.to_string(), cost: *admitted, expires_at: now + chrono::Duration::seconds(1),
        }).collect();
        let allowance = Allowance { remaining: Some(1000), reset_at: Some(now + chrono::Duration::seconds(100)), leases, ..Allowance::default() };
        let mut ledger = Ledger::default();
        ledger.allowances.insert("bucket".to_owned(), allowance);
        let mut order: Vec<usize> = (0..costs.len()).collect();
        if reverse { order.reverse(); }
        let mut charged = 0;
        for index in order {
            ledger.prune(settled_at);
            let (admitted, reported) = costs.get(index).copied().expect("generated receipt exists");
            let allowance = ledger.allowances.get_mut("bucket").expect("active allowance retained");
            let id = index.to_string();
            allowance.settle(LeaseReceipt { id: &id, admitted_cost: admitted }, Some(&Observed {
                points: Some(reported), reset_at: reset.then_some(now + chrono::Duration::seconds(200)), ..Observed::default()
            }), settled_at);
            charged += if expired && !reset { admitted.max(reported) } else { reported };
        }
        let allowance = ledger.allowances.get("bucket").expect("settled cost retained");
        if reset { prop_assert_eq!(allowance.pending_cost, charged, "each receipt contributes its cost once to the new window"); }
        else { prop_assert_eq!(allowance.remaining, Some(1000 - charged), "receipt order must preserve the total charge"); }
        prop_assert!(allowance.leases.is_empty(), "all receipts consumed their active leases");
        prop_assert!(allowance.expired.is_empty(), "all receipts consumed their expiry records");
    }

    #[test]
    fn late_cost_reconciles_the_original_charge(admitted in 1_u32..50, reported in 1_u32..100, expired in any::<bool>(), reset in any::<bool>(), prune in any::<bool>()) {
        let now = DateTime::<Utc>::UNIX_EPOCH;
        let mut allowance = Allowance {
            remaining: Some(1000), reset_at: Some(now + chrono::Duration::seconds(100)),
            leases: vec![Lease { id: "request".to_owned(), cost: admitted, expires_at: now + chrono::Duration::seconds(1) }],
            ..Allowance::default()
        };
        let settlement_time = now + chrono::Duration::seconds(if expired { 2 } else { 0 });
        if prune {
            let mut ledger = Ledger::default();
            ledger.allowances.insert("bucket".to_owned(), allowance);
            ledger.prune(settlement_time);
            allowance = ledger.allowances.remove("bucket").expect("live allowance survives prune");
        } else if expired { allowance.refresh(settlement_time); }
        let receipt = LeaseReceipt { id: "request", admitted_cost: admitted };
        let observed = Observed { points: Some(reported), reset_at: reset.then_some(now + chrono::Duration::seconds(200)), ..Observed::default() };
        allowance.settle(receipt, Some(&observed), settlement_time);
        if reset {
            prop_assert_eq!(allowance.pending_cost, reported, "new window must carry the full reported cost");
        } else {
            prop_assert_eq!(allowance.remaining, Some(1000 - if expired { admitted.max(reported) } else { reported }), "late reports retain the conservative maximum cost");
        }
        prop_assert!(allowance.leases.is_empty(), "settlement consumes the reservation");
        prop_assert!(allowance.expired.is_empty(), "settlement consumes its expired receipt");
    }
}
