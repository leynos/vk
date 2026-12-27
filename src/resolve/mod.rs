//! Resolve pull request review comments via the GitHub API.
//!
//! This module orders a prepared GraphQL lookup, optional reply, and resolution.

use crate::VkError;
use crate::ref_parser::RepoInfo;
use tracing::{Instrument, debug_span};

pub(crate) mod graphql;
#[cfg(feature = "unstable-rest-resolve")]
pub(crate) mod rest;
#[cfg(feature = "unstable-rest-resolve")]
mod rest_invariants;
#[cfg(feature = "unstable-rest-resolve")]
mod rest_metrics;
#[cfg(test)]
mod span_suspension_tests;
mod workflow;

/// Comment location within a pull request review thread.
#[derive(Copy, Clone, Debug)]
pub struct CommentRef<'a> {
    /// Repository containing the comment.
    pub repo: &'a RepoInfo,
    /// Pull-request number containing the comment.
    pub pull_number: u64,
    /// Database identifier of the comment.
    pub comment_id: u64,
}

/// Resolve a pull request review comment and optionally post a reply.
///
/// The command handler supplies a lookup, a lazy reply and a resolution
/// operation. The reply is polled only after the lookup succeeds. Configure
/// any GraphQL transcript when constructing the adapter at the command edge.
///
/// Returns [`VkError::RequestContext`] if an HTTP request fails.
/// Returns [`crate::MissingResource::Comment`] if the comment cannot be located.
///
/// # Examples
///
/// Basic usage without a reply:
///
/// ```no_run
/// # use crate::{ref_parser::RepoInfo, resolve::{resolve_comment, CommentRef}, VkError};
/// # async fn run() -> Result<(), VkError> {
/// let repo = RepoInfo { owner: "octocat", name: "hello" };
/// resolve_comment(
///     CommentRef { repo: &repo, pull_number: 1, comment_id: 2 },
///     async { Ok(String::from("thread")) },
///     async { Ok(false) },
///     async |_| Ok(()),
/// ).await?;
/// # Ok(())
/// # }
/// ```
pub async fn resolve_comment(
    reference: CommentRef<'_>,
    lookup: impl Future<Output = Result<String, VkError>>,
    reply: impl Future<Output = Result<bool, VkError>>,
    resolve: impl AsyncFnOnce(&str) -> Result<(), VkError>,
) -> Result<(), VkError> {
    in_resolve_span(reference, async move {
        let lookup = lookup.instrument(debug_span!("thread_lookup"));
        workflow::execute(lookup, reply, async |thread| {
            resolve(thread)
                .instrument(debug_span!("resolve_thread"))
                .await
        })
        .await
    })
    .await
}

/// Scope one resolution to its polls so unrelated tasks cannot inherit its span.
async fn in_resolve_span<T>(reference: CommentRef<'_>, operation: impl Future<Output = T>) -> T {
    let span = debug_span!(
        "resolve_comment",
        owner = reference.repo.owner,
        repo = reference.repo.name,
        pull_number = reference.pull_number,
        comment_id = reference.comment_id
    );
    operation.instrument(span).await
}

#[cfg(test)]
mod span_tests {
    //! Interleave two futures to check span isolation at suspension points.

    use super::{CommentRef, RepoInfo, in_resolve_span};
    use tracing::Span;

    #[tokio::test]
    async fn suspended_resolution_leaves_the_sibling_outside_its_span() {
        let _subscriber = tracing::subscriber::set_default(tracing_subscriber::registry());
        let repo = RepoInfo {
            owner: "o".into(),
            name: "r".into(),
        };
        let reference = CommentRef {
            repo: &repo,
            pull_number: 83,
            comment_id: 1,
        };
        let (release, suspended) = tokio::sync::oneshot::channel();
        let operation = in_resolve_span(reference, async {
            let parent = Span::current();
            assert_eq!(
                parent.metadata().map(tracing::Metadata::name),
                Some("resolve_comment"),
                "resolution must enter its named span"
            );
            suspended.await.expect("sibling releases resolution");
            assert_eq!(
                Span::current().id(),
                parent.id(),
                "resumption must restore the original span"
            );
        });
        let sibling = async {
            assert!(
                Span::current().is_none(),
                "sibling inherited the suspended resolution"
            );
            release.send(()).expect("resolution must be waiting");
        };
        tokio::join!(biased; operation, sibling);
    }
}
