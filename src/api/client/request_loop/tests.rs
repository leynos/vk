//! Verify reset timing through the direct client and a loopback response.

use std::time::Duration;

#[tokio::test]
async fn reset_delay_uses_the_injected_observation_time() {
    use crate::api::client::tests::{create_test_server, payload_for};
    use http_body_util::Full;
    use hyper::{Response, body::Bytes};
    use std::convert::Infallible;
    use std::sync::atomic::Ordering;
    use std::time::SystemTime;

    let (client, listener, requests) = create_test_server(|_| async {
        Ok::<_, Infallible>(
            Response::builder()
                .status(403)
                .header("x-ratelimit-remaining", "0")
                .header("x-ratelimit-reset", "160")
                .body(Full::new(Bytes::from_static(b"{}")))
                .expect("valid test rate limit"),
        )
    });
    let mut client = client.with_wall_time(|| SystemTime::UNIX_EPOCH + Duration::from_secs(100));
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
