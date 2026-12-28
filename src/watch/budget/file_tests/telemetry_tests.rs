//! Telemetry expectations for the file budget.

use super::*;

#[rstest]
#[tokio::test]
async fn each_busy_wait_is_counted_until_the_request_is_admitted(
    state_home: StateHome,
) -> TestResult {
    let home = state_home?;
    let clock = FakeClock::new();
    let budget = budget(&home, &clock);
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
    Ok(())
}

#[rstest]
#[case::kept(false, "recorded")]
#[case::lost(true, "ledger_unavailable")]
#[tokio::test]
async fn a_cooldown_is_counted_by_whether_the_ledger_kept_it(
    state_home: StateHome,
    #[case] is_ledger_damaged: bool,
    #[case] outcome: &str,
) -> TestResult {
    let home = state_home?;
    let clock = FakeClock::new();
    let budget = budget(&home, &clock);
    let held = admitted(&budget, REST).await;
    if is_ledger_damaged {
        let ledger = home.path().join("vk").join("watch-ledger.json");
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
    Ok(())
}
