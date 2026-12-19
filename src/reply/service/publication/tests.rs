//! Verify cancellation at the write boundary.

use super::*;
use rstest::rstest;
use std::{
    cell::Cell,
    future::{poll_fn, ready},
    task::Poll,
    time::Duration,
};

/// Cancellation selected before the write future is first polled.
#[tokio::test]
async fn cancellation_before_poll_reports_not_posted() {
    let attempt = PostAttempt::new("Example");
    let was_polled = Cell::new(false);
    let write = poll_fn(|_| {
        was_polled.set(true);
        Poll::<Result<(), Failure>>::Pending
    });
    let result = post_stage(
        Instant::now() + Duration::from_secs(1),
        &attempt,
        write,
        ready(()),
    )
    .await;
    assert!(
        matches!(result, Err(error) if error.exit_code == 130 && error.write_state == "not_posted"),
        "cancellation before dispatch must preserve not_posted"
    );
    assert!(!was_polled.get(), "the write future must remain unpolled");
}

#[rstest]
#[case(PostPhase::Dispatched, "unknown")]
#[case(PostPhase::Created, "posted")]
#[tokio::test]
async fn cancellation_after_dispatch(#[case] phase: PostPhase, #[case] expected: &str) {
    let attempt = PostAttempt::new("Example");
    let write = poll_fn(|cx| {
        attempt.dispatched();
        if matches!(phase, PostPhase::Created) {
            attempt.created();
        }
        cx.waker().wake_by_ref();
        Poll::<Result<(), Failure>>::Pending
    });
    let cancellation = poll_fn(|_| {
        if matches!(attempt.phase(), PostPhase::Idle) {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    });
    let result = post_stage(
        Instant::now() + Duration::from_secs(1),
        &attempt,
        write,
        cancellation,
    )
    .await;
    assert!(
        matches!(result, Err(error) if error.exit_code == 5 && error.write_state == expected),
        "interrupted write must retain {expected} state"
    );
}
