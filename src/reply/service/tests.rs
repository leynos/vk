//! Verify the domain workflow with injected effects and no runtime dependencies.

use super::*;
use std::{cell::Cell, future::Future, time::SystemTime};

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
    fn reconciliation(&self, _: &'static str) {}
}

/// Count effects after target discovery to prove preview has no write path.
struct PreviewApi {
    posts: Cell<u32>,
    listings: Cell<u32>,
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
                author: "mona".into(),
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
        std::future::ready(Err(Failure::new("failed", "unexpected_list")))
    }
    fn post(
        &self,
        _: &Reference,
        _: &Comment,
        _: &PostAttempt<'_>,
    ) -> impl Future<Output = Result<ApiComment, Failure>> {
        self.posts.set(self.posts.get() + 1);
        std::future::ready(Err(Failure::new("failed", "unexpected_post")))
    }
    fn read_back(
        &self,
        _: &Reference,
        _: u64,
    ) -> impl Future<Output = Result<ApiComment, Failure>> {
        std::future::ready(Err(Failure::new("failed", "unexpected_read")))
    }
}

/// Preview composes the message without dispatching or looking for duplicates.
#[tokio::test]
async fn dry_run_never_posts() {
    let api = PreviewApi {
        posts: Cell::new(0),
        listings: Cell::new(0),
    };
    let input = RunInput {
        reference: Reference {
            repository: "acme/tool".into(),
            number: Some(12),
            comment_id: 42,
            kind: CommentKind::Issue,
        },
        body: "Example".into(),
        tracking_id: "abc".into(),
        explicit_tracking_id: true,
        options: ComposeOptions::default(),
        dry_run: true,
    };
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
    assert_eq!(api.posts.get(), 0, "preview must not dispatch a POST");
    assert_eq!(api.listings.get(), 0, "preview must not list duplicates");
}
