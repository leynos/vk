//! Verify cancellation at the write boundary.

use super::*;
use crate::identifiers::{
    CommentId, ResourceNumber, test_comment_id as cid, test_resource_number as rn,
};
use crate::reply::runtime;
use proptest::prelude::*;
use rstest::rstest;
use std::{
    cell::Cell,
    future::{Future, poll_fn, ready},
    task::Poll,
};

/// Invoke a bounded stage with termination already selected.
struct InterruptBeforePoll;

impl Stages for InterruptBeforePoll {
    fn bounded<T>(
        &self,
        _: &'static str,
        _: impl Future<Output = T>,
    ) -> impl Future<Output = Result<T, Failure>> {
        ready(Err(Failure::new("interrupted", "interrupted")))
    }
}

/// Poll the write once, then simulate cancellation while it is pending.
struct InterruptAfterPoll;

impl Stages for InterruptAfterPoll {
    async fn bounded<T>(
        &self,
        _: &'static str,
        operation: impl Future<Output = T>,
    ) -> Result<T, Failure> {
        let mut operation = std::pin::pin!(operation);
        poll_fn(|cx| {
            let _ = operation.as_mut().poll(cx);
            Poll::Ready(Err(Failure::new("interrupted", "interrupted")))
        })
        .await
    }
}

/// Cancellation selected before the write future is first polled.
#[tokio::test]
async fn cancellation_before_poll_reports_not_posted() {
    let attempt = PostAttempt::new("Example");
    let was_polled = Cell::new(false);
    let write = poll_fn(|_| {
        was_polled.set(true);
        Poll::<Result<(), Failure>>::Pending
    });
    let result = post_stage(&InterruptBeforePoll, &attempt, write).await;
    assert!(
        matches!(result, Err(error) if error.class == "interrupted" && error.write_state == "not_posted"),
        "cancellation before dispatch must preserve not_posted"
    );
    assert!(!was_polled.get(), "the write future must remain unpolled");
}

/// A signal received after a read must prevent a later network write.
#[tokio::test]
async fn cancellation_between_stages_keeps_post_unpolled() {
    let (send, receive) = tokio::sync::oneshot::channel::<()>();
    let cancel = runtime::cancellation(async move {
        let _ = receive.await;
    });
    let stages = runtime::Stages::for_test(&cancel);
    stages
        .stage("target_read", ready(Ok::<(), Failure>(())))
        .await
        .expect("first stage should complete before cancellation");
    send.send(())
        .expect("listener should remain alive between stages");

    let attempt = PostAttempt::new("Example");
    let was_polled = Cell::new(false);
    let write = poll_fn(|_| {
        was_polled.set(true);
        Poll::<Result<(), Failure>>::Pending
    });
    let result = post_stage(&stages, &attempt, write).await;
    assert!(
        matches!(result, Err(error) if error.class == "interrupted" && error.write_state == "not_posted"),
        "cancellation between stages must stop before dispatch"
    );
    assert!(
        !was_polled.get(),
        "POST must remain unpolled after cancellation"
    );
}

/// A transport failure cannot infer a recent listing window without Date.
struct MissingAnchor {
    /// Number of listing attempts, expected to stay zero.
    listings: Cell<u32>,
    /// Server hint from a failed recovery lookup.
    retry_after_seconds: Option<u64>,
}

impl ReplyApi for MissingAnchor {
    fn identity(&self) -> impl Future<Output = Result<crate::reply::core::Login, Failure>> {
        ready(Ok("writer".into()))
    }
    fn target(
        &self,
        _: &super::super::super::Reference,
    ) -> impl Future<Output = Result<(Comment, Option<std::time::SystemTime>), Failure>> {
        ready(Err(Failure::target("unexpected_target")))
    }
    fn list(
        &self,
        _: &super::super::super::Reference,
        _: ResourceNumber,
        _: Listing,
    ) -> impl Future<Output = Result<Vec<ApiComment>, Failure>> {
        self.listings.set(self.listings.get() + 1);
        let mut error = Failure::new("rate_limited", "rate_limited");
        error.set_retry_after(self.retry_after_seconds);
        ready(Err(error))
    }
    fn post(
        &self,
        _: &super::super::super::Reference,
        _: &Comment,
        _: &PostAttempt<'_>,
    ) -> impl Future<Output = Result<ApiComment, Failure>> {
        ready(Err(Failure::unverified("write_outcome_unknown", "unknown")))
    }
    fn read_back(
        &self,
        _: &super::super::super::Reference,
        _: CommentId,
    ) -> impl Future<Output = Result<ApiComment, Failure>> {
        ready(Err(Failure::target("unexpected_read")))
    }
}

/// Construct one request shared by ambiguous-write recovery cases.
fn recovery_input() -> RunInput {
    RunInput {
        reference: super::super::super::Reference {
            repository: crate::repo_slug::RepoSlug::parse("acme/tool").expect("valid repository"),
            number: Some(rn(12)),
            comment_id: cid(42),
            kind: CommentKind::Issue,
        },
        body: "Fixed.".into(),
        tracking_id: "abc".into(),
        explicit_tracking_id: false,
        options: crate::reply::ComposeOptions::default(),
        dry_run: false,
    }
}

/// A missing server Date leaves the write unknown without a speculative read.
#[tokio::test]
async fn missing_date_blocks_recent_reconciliation() {
    let input = recovery_input();
    let target = intent_target(false);
    let intent = Intent {
        input: &input,
        target: &target,
        body: "Fixed.\n\n<!-- vk-reply:abc -->",
        login: "writer",
        observed_at: None,
    };
    let adapter = MissingAnchor {
        listings: Cell::new(0),
        retry_after_seconds: None,
    };
    let cancel = never_cancel();
    let stages = runtime::Stages::for_test(&cancel);
    let result = intent.publish(&adapter, &stages).await;
    assert_eq!(
        result
            .err()
            .map(|e| (e.code, e.write_state, e.reconciliation)),
        Some(("write_outcome_unknown", "unknown", Some("failed"))),
        "missing Date cannot establish whether the write landed"
    );
    assert_eq!(
        adapter.listings.get(),
        0,
        "no unbounded listing should start"
    );
}

/// A failed recovery remains uncertain and retains the safe retry hint.
#[tokio::test]
async fn failed_recovery_keeps_unknown_state_and_retry_delay() {
    let input = recovery_input();
    let target = intent_target(false);
    let intent = Intent {
        input: &input,
        target: &target,
        body: "Fixed.\n\n<!-- vk-reply:abc -->",
        login: "writer",
        observed_at: Some(std::time::UNIX_EPOCH),
    };
    let adapter = MissingAnchor {
        listings: Cell::new(0),
        retry_after_seconds: Some(60),
    };
    let cancel = never_cancel();
    let stages = runtime::Stages::for_test(&cancel);
    let failure = intent
        .publish(&adapter, &stages)
        .await
        .err()
        .expect("failed recovery must remain uncertain");
    assert_eq!(
        failure.class, "outcome_unverified",
        "write remains uncertain"
    );
    assert_eq!(failure.write_state, "unknown", "no second post is safe");
    assert_eq!(failure.retry_after_seconds, Some(60), "retain retry hint");
    assert_eq!(
        failure.reconciliation,
        Some("failed"),
        "record failed recovery"
    );
    assert_eq!(adapter.listings.get(), 1, "attempt one recovery lookup");
}

/// Test cancellation factory that leaves the command running.
fn never_cancel() -> runtime::Cancel {
    runtime::cancellation(std::future::pending())
}

#[rstest]
#[case(PostPhase::Dispatched, "unknown")]
#[case(PostPhase::Accepted, "posted")]
#[tokio::test]
async fn cancellation_after_dispatch(#[case] phase: PostPhase, #[case] expected: &str) {
    let attempt = PostAttempt::new("Example");
    let write = poll_fn(|cx| {
        attempt.dispatched();
        if matches!(phase, PostPhase::Accepted) {
            attempt.accepted();
        }
        cx.waker().wake_by_ref();
        Poll::<Result<(), Failure>>::Pending
    });
    let result = post_stage(&InterruptAfterPoll, &attempt, write).await;
    assert!(
        matches!(result, Err(error) if error.class == "outcome_unverified" && error.write_state == expected),
        "interrupted write must retain {expected} state"
    );
}

/// A received refusal remains definitive while its response body is stalled.
#[tokio::test]
async fn cancellation_after_refusal_keeps_not_posted() {
    let attempt = PostAttempt::new("Example");
    let write = poll_fn(|cx| {
        attempt.dispatched();
        let mut refusal = Failure::new("rate_limited", "rate_limited");
        refusal.set_retry_after(Some(60));
        attempt.rejected(refusal);
        cx.waker().wake_by_ref();
        Poll::<Result<(), Failure>>::Pending
    });
    let result = post_stage(&InterruptAfterPoll, &attempt, write).await;
    let error = result.expect_err("cancellation must stop the stage");
    assert_eq!(error.class, "rate_limited", "retain the rate limit");
    assert_eq!(error.write_state, "not_posted", "retain the refusal");
    assert_eq!(
        error.retry_after_seconds,
        Some(60),
        "retain the retry delay"
    );
}

/// Build a complete listing with echoes, copied text and another thread.
fn candidates(is_inline: bool, include_original: bool) -> Vec<ApiComment> {
    let root = is_inline.then_some(41);
    let exact = "Fixed.\n\n<!-- vk-reply:abc -->";
    let cases = [
        (50, "bot", "Tracking-ID: abc", root),
        (51, "other", exact, root),
        (
            52,
            if is_inline { "writer" } else { "other" },
            exact,
            Some(999),
        ),
        (53, "other", "unrelated abc", root),
    ];
    let mut comments: Vec<_> = cases
        .into_iter()
        .map(|(id, author, body, root_id)| ApiComment {
            comment: Comment {
                id: cid(id),
                number: rn(12),
                url: format!("https://github.com/acme/tool/pull/12#issuecomment-{id}"),
                author: author.into(),
                author_id: Some(19),
                author_type: crate::reply::core::AuthorKind::User,
                kind: if is_inline {
                    CommentKind::Inline
                } else {
                    CommentKind::Issue
                },
                root_id: root_id.map(cid),
                body: body.into(),
            },
            created_at: "2026-12-12T10:11:12Z".into(),
        })
        .collect();
    if include_original {
        comments.push(ApiComment {
            comment: Comment {
                id: cid(99),
                number: rn(12),
                url: "https://github.com/acme/tool/pull/12#issuecomment-99".into(),
                author: "writer".into(),
                author_id: Some(17),
                author_type: crate::reply::core::AuthorKind::User,
                kind: if is_inline {
                    CommentKind::Inline
                } else {
                    CommentKind::Issue
                },
                root_id: root.map(cid),
                body: exact.into(),
            },
            created_at: "2026-12-12T10:11:12Z".into(),
        });
    }
    comments
}

/// Vary the target kind while keeping the caller's expected message fixed.
fn intent_target(is_inline: bool) -> Comment {
    Comment {
        id: cid(42),
        number: rn(12),
        url: "https://github.com/acme/tool/pull/12#issuecomment-42".into(),
        author: "mona".into(),
        author_id: Some(20),
        author_type: crate::reply::core::AuthorKind::User,
        kind: if is_inline {
            CommentKind::Inline
        } else {
            CommentKind::Issue
        },
        root_id: is_inline.then_some(cid(41)),
        body: String::new(),
    }
}

proptest! {
    #[test]
    fn duplicate_selection_respects_writer_and_thread(
        is_inline in any::<bool>(),
        include_original in any::<bool>(),
        order in any::<[u16; 5]>(),
        include_conflicts in any::<bool>(),
    ) {
        let target = intent_target(is_inline);
        let input = RunInput {
            reference: super::super::super::Reference {
                repository: crate::repo_slug::RepoSlug::parse("acme/tool").expect("valid repository"), number: Some(rn(12)), comment_id: cid(42),
                kind: target.kind,
            },
            body: "Fixed.".into(), tracking_id: "abc".into(),
            explicit_tracking_id: true, options: crate::reply::ComposeOptions::default(),
            dry_run: false,
        };
        let intent = Intent {
            input: &input, target: &target,
            body: "Fixed.\n\n<!-- vk-reply:abc -->",
            login: "writer", observed_at: None,
        };
        let mut ranked: Vec<_> = order.into_iter()
            .zip(candidates(is_inline, include_original))
            .filter(|(_, candidate)| include_conflicts || candidate.comment.id == cid(99))
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        let comments = ranked.into_iter().map(|(_, candidate)| candidate).collect();
        let selection = intent.select(comments, Some("writer"));
        if include_original {
            let found = selection.expect("complete listing should succeed")
                .expect("eligible original should win");
            prop_assert_eq!(found.comment.id, cid(99), "echoes and copies cannot win");
        } else if !include_conflicts {
            prop_assert!(matches!(selection, Ok(None)), "absence must allow a fresh write");
        } else {
            prop_assert!(matches!(selection, Err(error) if error.code == "tracking_id_conflict"),
                "carriers without a matching original must be a conflict");
        }
    }
}
