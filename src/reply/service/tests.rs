//! Verify the domain workflow with injected effects and no runtime dependencies.

use super::*;
use crate::reply::outcome::FailureClass;
use std::{
    cell::Cell,
    future::Future,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Immediately run effects without introducing a clock or cancellation source.
struct DirectStages;

impl Stages for DirectStages {
    async fn bounded<T>(
        &self,
        _: &'static str,
        operation: impl Future<Output = T>,
    ) -> Result<T, Failure> {
        Ok(operation.await)
    }
}

/// Count effects after target discovery to prove preview has no write path.
struct PreviewApi {
    posts: Cell<u32>,
    listings: Cell<u32>,
    author: &'static str,
    existing: Option<Comment>,
}

impl ReplyApi for PreviewApi {
    fn identity(&self) -> impl Future<Output = Result<String, Failure>> {
        std::future::ready(Ok("writer".into()))
    }
    fn target(
        &self,
        _: &Reference,
    ) -> impl Future<Output = Result<(Comment, Option<SystemTime>), Failure>> {
        std::future::ready(Ok((
            Comment {
                id: 42,
                number: 12,
                url: "https://github.com/acme/tool/issues/12#issuecomment-42".into(),
                author: self.author.into(),
                mention_name: self.author.into(),
                author_id: Some(17),
                author_type: super::super::core::AuthorKind::User,
                kind: CommentKind::Issue,
                root_id: None,
                body: String::new(),
            },
            None,
        )))
    }
    fn list(
        &self,
        _: &Reference,
        _: u64,
        _: Listing,
    ) -> impl Future<Output = Result<Vec<ApiComment>, Failure>> {
        self.listings.set(self.listings.get() + 1);
        std::future::ready(
            self.existing
                .as_ref()
                .map(|comment| {
                    vec![ApiComment {
                        comment: comment.clone(),
                        created_at: "2026-12-12T10:11:12Z".into(),
                    }]
                })
                .ok_or_else(|| Failure::new(FailureClass::Failed, "unexpected_list")),
        )
    }
    fn prepare_post(
        &self,
        _: &Reference,
        _: &Comment,
        _: &PostAttempt<'_>,
    ) -> Result<impl Future<Output = Result<ApiComment, Failure>>, Failure> {
        self.posts.set(self.posts.get() + 1);
        Ok(std::future::ready(Err(Failure::new(
            FailureClass::Failed,
            "unexpected_post",
        ))))
    }
    fn read_back(
        &self,
        _: &Reference,
        _: u64,
    ) -> impl Future<Output = Result<ApiComment, Failure>> {
        std::future::ready(Err(Failure::new(FailureClass::Failed, "unexpected_read")))
    }
}

/// Reuse the exact same reference and body for preview and replay.
fn example_input(dry_run: bool, explicit_tracking_id: bool) -> RunInput {
    RunInput {
        reference: Reference {
            repository: "acme/tool".into(),
            number: Some(12),
            comment_id: 42,
            kind: CommentKind::Issue,
        },
        body: "Example".into(),
        tracking_id: "abc".into(),
        explicit_tracking_id,
        options: ComposeOptions::default(),
        dry_run,
    }
}

/// Preview composes the message without dispatching or looking for duplicates.
#[tokio::test]
async fn dry_run_never_posts() {
    let api = PreviewApi {
        posts: Cell::new(0),
        listings: Cell::new(0),
        author: "mona",
        existing: None,
    };
    let input = example_input(true, true);
    let result = run(&api, input, "owner", &DirectStages)
        .await
        .expect("preview should succeed");
    assert!(
        result
            .preview
            .as_deref()
            .is_some_and(|body| body.contains("Example")),
        "preview must contain the composed caller message"
    );
    assert!(
        result.reply.is_none(),
        "preview cannot claim a stored reply"
    );
    assert_eq!(
        result.posting_login.as_deref(),
        Some("writer"),
        "preview must report the verified posting login"
    );
    assert_eq!(api.posts.get(), 0, "preview must not dispatch a POST");
    assert_eq!(api.listings.get(), 0, "preview must not list duplicates");
}

/// The domain computes the sixty-second recovery allowance without HTTP.
#[rstest::rstest]
#[case(120, 60)]
#[case(30, -30)]
fn reconciliation_cutoff_precedes_observation(#[case] observed: u64, #[case] expected: i64) {
    let observation = UNIX_EPOCH + Duration::from_secs(observed);
    let cutoff = recent_since(observation);
    let expected_time = if expected >= 0 {
        UNIX_EPOCH + Duration::from_secs(expected.unsigned_abs())
    } else {
        UNIX_EPOCH - Duration::from_secs(expected.unsigned_abs())
    };
    assert_eq!(
        cutoff, expected_time,
        "recovery cutoff must precede observation by sixty seconds"
    );
}

/// A failed duplicate query prevents dispatch. A fresh ID permits one attempt.
#[rstest::rstest]
#[case::duplicate_query(true, 1, 0, "duplicate_check_incomplete")]
#[case::fresh_write(false, 0, 1, "unexpected_post")]
#[tokio::test]
async fn same_author_is_returned_after_target_read(
    #[case] supplied: bool,
    #[case] lists: u32,
    #[case] posts: u32,
    #[case] code: &str,
) {
    let api = PreviewApi {
        posts: Cell::new(0),
        listings: Cell::new(0),
        author: "writer",
        existing: None,
    };
    let input = example_input(false, supplied);
    let failure = run(&api, input, "owner", &DirectStages)
        .await
        .err()
        .expect("adapter should fail after target discovery");
    assert_eq!(failure.code, code, "wrong adapter failure");
    assert_eq!(api.listings.get(), lists, "wrong duplicate queries");
    assert_eq!(api.posts.get(), posts, "wrong number of posts");
    assert!(
        failure.context.author_is_reply_author,
        "failure must preserve same-author fact"
    );
}

/// An exact prior reply must complete the command at the read boundary.
#[tokio::test]
async fn existing_reply_skips_publication() {
    let mut api = PreviewApi {
        posts: Cell::new(0),
        listings: Cell::new(0),
        author: "mona",
        existing: None,
    };
    let preview = run(&api, example_input(true, true), "owner", &DirectStages)
        .await
        .expect("preview");
    api.existing = Some(Comment {
        id: 99,
        author: "writer".into(),
        mention_name: "writer".into(),
        url: "https://github.com/acme/tool/issues/12#issuecomment-99".into(),
        body: preview.preview.expect("composed body"),
        ..preview.target
    });
    let result = run(&api, example_input(false, true), "owner", &DirectStages)
        .await
        .expect("matching stored reply");
    assert!(result.deduplicated, "existing reply must be recognized");
    assert!(
        result.posting_login.is_none(),
        "posted and deduplicated results do not add preview identity"
    );
    assert_eq!(
        result.reply.expect("stored reply").comment.id,
        99,
        "wrong existing reply"
    );
    assert_eq!(api.listings.get(), 1, "only replay needs the listing");
    assert_eq!(api.posts.get(), 0, "replay must never dispatch");
}
