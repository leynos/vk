//! Metadata retention for a prompt GraphQL authentication failure.

use super::port::GraphQlRequest;
use super::request_loop::{NoopObserver, run_payload_once};
use super::retry_body_tests::failed_body;
use super::tests::{create_test_server, payload_for};
use hyper::{Response, StatusCode};
use serde_json::Value;
use std::convert::Infallible;
use std::time::{Duration as StdDuration, SystemTime};
use tokio::time::Duration;

use super::port::GraphQlHttpResponse;
use super::request_loop::{ResponseObserver, SingleAttemptError};
use bytes::Bytes;
use http_body_util::Full;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Slow observer that makes retry classification follow a visible wait.
struct SlowObserver;
impl ResponseObserver for SlowObserver {
    async fn observe(&self, _payload: &Value, _operation: &str, _response: &GraphQlHttpResponse) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

static OBSERVER_CLOCK_READS: AtomicUsize = AtomicUsize::new(0);
fn observer_wall_time() -> SystemTime {
    let seconds = if OBSERVER_CLOCK_READS.fetch_add(1, Ordering::SeqCst) == 0 {
        0
    } else {
        25
    };
    SystemTime::UNIX_EPOCH + StdDuration::from_secs(seconds)
}

#[tokio::test]
async fn stalled_401_exposes_headers_without_waiting_for_its_body() {
    let (mut client, join, requests) = create_test_server(|_| async {
        Ok::<_, Infallible>(
            Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .header("x-ratelimit-remaining", "19")
                .body(failed_body(true))
                .expect("valid response"),
        )
    });
    client.retry.request_timeout = Duration::from_secs(2);
    let observed = SystemTime::UNIX_EPOCH + StdDuration::from_secs(1_700_000_000);
    client.transport.wall_time = || SystemTime::UNIX_EPOCH + StdDuration::from_secs(1_700_000_000);
    let payload = payload_for("PromptAuth");
    let result: Result<(Value, _), _> = tokio::time::timeout(
        Duration::from_millis(500),
        run_payload_once(
            &client.transport,
            &NoopObserver,
            GraphQlRequest {
                payload: &payload,
                operation: "PromptAuth",
                timeout: client.retry.request_timeout,
            },
        ),
    )
    .await
    .expect("401 headers must return before the body deadline");
    let error = result.expect_err("401 must fail");
    let response = error
        .response()
        .expect("failed attempt must retain response headers");
    assert_eq!(response.status, 401, "the original 401 status must survive");
    assert_eq!(
        response.observed, observed,
        "the adapter observation must survive"
    );
    assert_eq!(
        response
            .headers
            .get("x-ratelimit-remaining")
            .expect("quota header"),
        "19",
        "a prompt 401 must still expose original quota headers"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "authentication must not retry"
    );
    join.shutdown().await;
}

#[derive(Clone, Copy, Debug)]
enum DelayedWaitCase {
    CompleteReset,
    FailedServerDate,
    FailedLimitDate,
}

static BODY_CLOCK_READS: AtomicUsize = AtomicUsize::new(0);
fn body_wall_time() -> SystemTime {
    let seconds = if BODY_CLOCK_READS.fetch_add(1, Ordering::SeqCst) == 0 {
        0
    } else {
        25
    };
    SystemTime::UNIX_EPOCH + StdDuration::from_secs(seconds)
}

/// Exercise one post-body absolute wait with a fresh, deterministic clock.
async fn delayed_wait(case: DelayedWaitCase) -> (crate::api::GraphQlError, usize) {
    use http_body_util::{BodyExt as _, StreamBody};
    use hyper::body::Frame;

    BODY_CLOCK_READS.store(0, Ordering::SeqCst);
    let (mut client, listener, requests) = create_test_server(move |_| async move {
        let delayed = futures::stream::once(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if matches!(case, DelayedWaitCase::CompleteReset) {
                Ok(Frame::data(Bytes::from_static(b"{}")))
            } else {
                Err(std::io::Error::other("broken delayed body"))
            }
        });
        let mut response = Response::builder().status(match case {
            DelayedWaitCase::FailedServerDate => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::TOO_MANY_REQUESTS,
        });
        if !matches!(case, DelayedWaitCase::FailedServerDate) {
            response = response.header("x-ratelimit-remaining", "0");
        }
        response = match case {
            DelayedWaitCase::CompleteReset => response.header("x-ratelimit-reset", "31"),
            _ => response.header(
                "retry-after",
                httpdate::fmt_http_date(SystemTime::UNIX_EPOCH + StdDuration::from_secs(31)),
            ),
        };
        Ok::<_, Infallible>(
            response
                .body(StreamBody::new(delayed).boxed_unsync())
                .expect("valid delayed response"),
        )
    });
    client.transport.wall_time = body_wall_time;
    client.retry.attempts = 0;
    let error = client
        .run_payload::<Value>(&payload_for("DelayedWait"), "DelayedWait")
        .await
        .expect_err("directed wait must stop without retries");
    let count = requests.load(Ordering::SeqCst);
    listener.shutdown().await;
    (error, count)
}

#[tokio::test]
async fn absolute_waits_use_clock_after_completed_and_failed_bodies() {
    for case in [
        DelayedWaitCase::CompleteReset,
        DelayedWaitCase::FailedServerDate,
        DelayedWaitCase::FailedLimitDate,
    ] {
        let (error, count) = delayed_wait(case).await;
        let is_expected = match case {
            DelayedWaitCase::FailedServerDate => matches!(error,
                crate::api::GraphQlError::ServerRetryAfter { retry_after, .. }
                if retry_after == Duration::from_secs(6)),
            _ => matches!(
                error,
                crate::api::GraphQlError::RateLimit {
                    retry_after_seconds: Some(6),
                    ..
                }
            ),
        };
        assert!(
            is_expected,
            "absolute wait must use the post-body clock for {case:?}: {error:?}"
        );
        assert_eq!(count, 1, "only one attempt is allowed for {case:?}");
    }
}

#[tokio::test]
async fn absolute_wait_uses_clock_after_response_observer() {
    use std::sync::atomic::Ordering;

    OBSERVER_CLOCK_READS.store(0, Ordering::SeqCst);
    let (mut client, listener, requests) = create_test_server(|_| async {
        Ok::<_, Infallible>(
            Response::builder()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("x-ratelimit-remaining", "0")
                .header("x-ratelimit-reset", "31")
                .body(Full::new(Bytes::from_static(b"{}")))
                .expect("valid rate-limited response"),
        )
    });
    client.transport.wall_time = observer_wall_time;
    let payload = payload_for("ObservedWait");
    let error: SingleAttemptError<_> = run_payload_once::<_, _, Value>(
        &client.transport,
        &SlowObserver,
        GraphQlRequest {
            payload: &payload,
            operation: "ObservedWait",
            timeout: Duration::from_secs(30),
        },
    )
    .await
    .expect_err("rate limit must fail after observation");
    listener.shutdown().await;
    assert!(
        matches!(
            error,
            SingleAttemptError::Protocol {
                error: crate::api::GraphQlError::RateLimit {
                    retry_after_seconds: Some(6),
                    ..
                },
                ..
            }
        ),
        "absolute wait must be measured after the observer: {error:?}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "only one request was sent"
    );
}
