//! Verify the running service records low-cardinality outcomes and fails closed.

use super::*;
use crate::watch::telemetry::recorded;
use rstest::rstest;
use std::time::Duration;
use std::{cell::Cell, future::poll_fn, task::Poll};

/// This adapter must never see a request past a refused identity.
struct Refused;

impl ReplyApi for Refused {
    fn identity(&self) -> impl Future<Output = Result<String, Failure>> {
        std::future::ready(Ok("Owner".into()))
    }

    fn target(
        &self,
        _: &Reference,
    ) -> impl Future<Output = Result<(Comment, Option<String>), Failure>> {
        std::future::ready(Err(Failure::new("failed", "unexpected_request")))
    }

    fn list(
        &self,
        _: &Reference,
        _: u64,
        _: Listing<'_>,
    ) -> impl Future<Output = Result<Vec<ApiComment>, Failure>> {
        std::future::ready(Err(Failure::new("failed", "unexpected_request")))
    }

    fn post(
        &self,
        _: &Reference,
        _: &Comment,
        _: &PostAttempt<'_>,
    ) -> impl Future<Output = Result<ApiComment, Failure>> {
        std::future::ready(Err(Failure::new("failed", "unexpected_request")))
    }

    fn read_back(
        &self,
        _: &Reference,
        _: u64,
    ) -> impl Future<Output = Result<ApiComment, Failure>> {
        std::future::ready(Err(Failure::new("failed", "unexpected_request")))
    }
}

#[rstest]
#[case("vk_reply_attempts_total", "outcome=authentication")]
#[case("vk_reply_stage_duration_seconds", "stage=identity_preflight")]
#[tokio::test]
async fn refused_attempt_is_observable(#[case] metric: &str, #[case] expected: &str) {
    let input = RunInput {
        reference: Reference {
            repository: "example/project".into(),
            number: None,
            comment_id: 42,
            kind: CommentKind::Issue,
        },
        body: "Example".into(),
        tracking_id: uuid::Uuid::new_v4().to_string(),
        explicit_tracking_id: false,
        options: ComposeOptions::default(),
        dry_run: false,
        deadline: Instant::now() + Duration::from_secs(30),
    };
    let observations = recorded(metric, || async {
        let result = run(&Refused, input, "owner", &never_cancel()).await;
        assert!(
            matches!(result, Err(error) if error.code == "unexpected_owner_identity"),
            "case folding must prevent a self-post"
        );
    })
    .await;
    assert!(
        observations
            .iter()
            .any(|(labels, value)| *value > 0 && labels.iter().any(|label| label == expected)),
        "expected a positive {metric} sample labelled {expected}, got {observations:?}"
    );
}

/// Test cancellation factory whose future never completes.
fn never_cancel() -> Cancel {
    crate::reply::runtime::cancellation(std::future::pending())
}

/// Ready cancellation wins before the domain operation is polled.
fn cancel_now() -> Cancel {
    crate::reply::runtime::cancellation(std::future::ready(()))
}

#[tokio::test]
async fn stage_uses_injected_cancellation_before_the_read() {
    let was_polled = Cell::new(false);
    let read = poll_fn(|_| {
        was_polled.set(true);
        Poll::<Result<(), Failure>>::Pending
    });
    let result = crate::reply::runtime::stage(
        Instant::now() + Duration::from_secs(1),
        "target_read",
        read,
        &cancel_now(),
    )
    .await;
    assert!(
        matches!(result, Err(error) if error.class == "interrupted"),
        "injected cancellation should stop the stage"
    );
    assert!(!was_polled.get(), "read must remain unpolled");
}
