//! Verify shared sequence injection for budgets using one ledger.

use super::*;

#[rstest]
#[tokio::test]
async fn cloned_sources_keep_shared_ledger_reservations_distinct(state_home: TempDir) {
    let clock = FakeClock::new();
    let ids = crate::watch::budget::lease_ids::LeaseIds::default();
    let first = budget(&state_home, &clock);
    let second = FileBudget::new(
        first.store().clone(),
        &clock,
        ("api.github.com", "6169914"),
        RESERVES,
    )
    .with_lease_ids(ids.clone());
    let first = FileBudget::new(
        first.store().clone(),
        &clock,
        ("api.github.com", "6169914"),
        RESERVES,
    )
    .with_lease_ids(ids);
    answered(&first, REST, &reporting(500)).await;
    let a = admitted(&first, REST).await;
    let b = admitted(&second, REST).await;
    assert_ne!(
        a.lease_id, b.lease_id,
        "budgets sharing a source must reserve distinct ledger entries"
    );
    let fresh = crate::watch::budget::lease_ids::LeaseIds::default();
    assert_eq!(
        fresh.next(),
        0,
        "fresh test sources start with a deterministic sequence"
    );
    assert_eq!(
        fresh.next(),
        1,
        "the source advances independently of production history"
    );
}
