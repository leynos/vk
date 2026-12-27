//! Compare the cumulative server wait with an independent remaining allowance.

use super::next_delay;
use crate::api::GraphQlError;
use proptest::prelude::*;
use std::time::Duration;

/// Model a retryable response with or without a server-directed delay.
fn refusal(kind: u8, seconds: u64) -> GraphQlError {
    match kind {
        0 => GraphQlError::HttpStatus {
            status: 502,
            message: "gateway failure".into(),
            details: None,
        },
        1 => GraphQlError::HttpStatus {
            status: 401,
            message: "authentication failure".into(),
            details: None,
        },
        2 => GraphQlError::ServerRetryAfter {
            context: "service unavailable".into(),
            status: 503,
            retry_after: Duration::from_secs(seconds),
            details: None,
        },
        _ => GraphQlError::RateLimit {
            errors: Vec::new(),
            has_data: false,
            context: "rate limit".into(),
            status: 429,
            kind: "secondary",
            retry_after_seconds: (kind == 3).then_some(seconds),
        },
    }
}

proptest! {
    #[test]
    fn only_accepted_server_delays_spend_the_allowance(
        budget in prop_oneof![0..120_u64, Just(u64::MAX)],
        events in prop::collection::vec(
            (0..5_u8, prop_oneof![0..30_u64, Just(u64::MAX)]), 1..50
        ),
    ) {
        let backoff = Duration::from_millis(50);
        let mut used = Duration::ZERO;
        let mut remaining = budget;
        for (kind, seconds) in events {
            let expected = match kind {
                0 => Some((backoff, false)),
                2 | 3 if seconds <= remaining => {
                    remaining -= seconds;
                    Some((Duration::from_secs(seconds), true))
                }
                _ => None,
            };
            let actual = next_delay(
                &refusal(kind, seconds),
                backoff,
                &mut used,
                Duration::from_secs(budget),
            );
            prop_assert_eq!(actual, expected, "wrong decision for kind {} and hint {}", kind, seconds);
            prop_assert_eq!(used, Duration::from_secs(budget - remaining), "wrong cumulative charge");
        }
    }
}

#[tokio::test]
async fn reset_delay_uses_the_injected_observation_time() {
    use crate::api::client::tests::{create_test_server, payload_for};
    use http_body_util::Full;
    use hyper::{Response, body::Bytes};
    use std::convert::Infallible;
    use std::sync::atomic::Ordering;
    use std::time::SystemTime;

    let (mut client, listener, requests) = create_test_server(|_| async {
        Ok::<_, Infallible>(
            Response::builder()
                .status(403)
                .header("x-ratelimit-remaining", "0")
                .header("x-ratelimit-reset", "160")
                .body(Full::new(Bytes::from_static(b"{}")))
                .expect("valid test rate limit"),
        )
    });
    client.transport.wall_time = || SystemTime::UNIX_EPOCH + Duration::from_secs(100);
    client.retry.request_timeout = Duration::from_secs(5);
    let result = client
        .run_payload::<serde_json::Value>(&payload_for("ResetClock"), "ResetClock")
        .await;
    listener.shutdown().await;
    let error = result.expect_err("the reset lies outside the retry budget");
    assert!(
        error.to_string().contains("retry after 60 seconds"),
        "expected the fixed observation interval: {error}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "an excessive wait must stop the read"
    );
}

/// Poll the timer before advancing virtual time so the wake-up is deliberately late.
#[rstest::rstest]
#[case::server(true, 3)]
#[case::ordinary(false, 2)]
#[tokio::test(start_paused = true)]
async fn only_server_waits_charge_late_wakeups(#[case] directed: bool, #[case] expected: u64) {
    let mut used = Duration::from_secs(2);
    {
        let wait = super::wait_for_retry(Duration::from_secs(2), directed, &mut used);
        tokio::pin!(wait);
        assert!(
            futures::poll!(&mut wait).is_pending(),
            "the retry must first sleep"
        );
        tokio::time::advance(Duration::from_secs(3)).await;
        wait.await;
    }
    assert_eq!(
        used,
        Duration::from_secs(expected),
        "only a directed wait consumes overshoot"
    );
}
