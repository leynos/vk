//! Resolve pull request review comments via the GitHub API.
//!
//! This module coordinates REST and GraphQL helpers to optionally post a reply
//! and mark the comment's thread as resolved.

use crate::ref_parser::RepoInfo;
use crate::{VkError, api::build_graphql_client};
use std::path::Path;
use tracing::{Instrument, debug_span};

#[cfg(feature = "unstable-rest-resolve")]
use std::time::Duration;

mod graphql;
#[cfg(feature = "unstable-rest-resolve")]
mod rest;
#[cfg(feature = "unstable-rest-resolve")]
mod rest_invariants;
#[cfg(feature = "unstable-rest-resolve")]
mod rest_metrics;
#[cfg(test)]
mod span_suspension_tests;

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

/// Options controlling comment resolution.
#[derive(Debug)]
pub struct ResolveOptions<'a> {
    /// Optional path for recording GraphQL requests and responses as JSON
    /// Lines.
    pub transcript: Option<&'a Path>,
    /// Validated REST override for the optional reply only.
    #[cfg(feature = "unstable-rest-resolve")]
    pub rest_endpoint: Option<crate::api::Endpoint>,
    /// Reply text to post before resolving.
    #[cfg(feature = "unstable-rest-resolve")]
    pub message: Option<String>,
    /// Total deadline applied to the REST reply.
    #[cfg(feature = "unstable-rest-resolve")]
    pub timeout: Duration,
    /// Connection deadline applied to the REST reply.
    #[cfg(feature = "unstable-rest-resolve")]
    pub connect_timeout: Duration,
}

/// Resolve a pull request review comment and optionally post a reply.
///
/// When `options.transcript` is provided, each GraphQL request and up to 500
/// characters of the response body (with `...` appended when truncated) is
/// recorded to that file. A transport failure, including a response-body read
/// failure after headers arrive, produces no entry for that attempt. If the
/// transcript file cannot be opened, a warning is logged (visible when
/// `RUST_LOG` enables warnings) and resolution continues without recording.
///
/// Returns [`VkError::RequestContext`] if an HTTP request fails.
/// Returns [`VkError::CommentNotFound`] if the comment cannot be located.
///
/// # Examples
///
/// Basic usage (default features):
///
/// ```no_run
/// # use crate::{ref_parser::RepoInfo, resolve::{resolve_comment, CommentRef, ResolveOptions}, VkError};
/// # async fn run() -> Result<(), VkError> {
/// let repo = RepoInfo { owner: "octocat", name: "hello" };
/// # #[cfg(not(feature = "unstable-rest-resolve"))]
/// let options = ResolveOptions { transcript: None };
/// # #[cfg(feature = "unstable-rest-resolve")]
/// let options = {
///     use std::time::Duration;
///     ResolveOptions {
///         transcript: None,
///         rest_endpoint: None,
///         message: None,
///         timeout: Duration::from_secs(10),
///         connect_timeout: Duration::from_secs(5),
///     }
/// };
/// resolve_comment(
///     "token",
///     &crate::api::Endpoint::default(),
///     CommentRef { repo: &repo, pull_number: 1, comment_id: 2 },
///     options,
/// ).await?;
/// # Ok(())
/// # }
/// ```
///
/// Resolving and posting a reply with transcript recording (requires
/// `unstable-rest-resolve`):
///
/// ```no_run
/// # use crate::{ref_parser::RepoInfo, resolve::{resolve_comment, CommentRef, ResolveOptions}, VkError};
/// use std::path::Path;
/// use std::time::Duration;
/// # async fn run() -> Result<(), VkError> {
/// let repo = RepoInfo { owner: "octocat", name: "hello" };
/// resolve_comment(
///     "token",
///     &crate::api::Endpoint::default(),
///     CommentRef { repo: &repo, pull_number: 1, comment_id: 2 },
///     ResolveOptions {
///         transcript: Some(Path::new("graphql.jsonl")),
///         rest_endpoint: None,
///         message: Some(String::from("Thanks")),
///         timeout: Duration::from_secs(10),
///         connect_timeout: Duration::from_secs(5),
///     },
/// ).await?;
/// # Ok(())
/// # }
/// ```
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-rest-resolve")))]
pub async fn resolve_comment(
    token: &str,
    graphql_endpoint: &crate::api::Endpoint,
    reference: CommentRef<'_>,
    options: ResolveOptions<'_>,
) -> Result<(), VkError> {
    in_resolve_span(reference, async move {
        #[cfg(feature = "unstable-rest-resolve")]
        let ResolveOptions {
            transcript,
            rest_endpoint,
            message,
            timeout,
            connect_timeout,
        } = options;
        #[cfg(not(feature = "unstable-rest-resolve"))]
        let ResolveOptions { transcript } = options;
        let gql = build_graphql_client(token, transcript, graphql_endpoint)?;
        let thread_id = graphql::get_thread_id(&gql, reference)
            .instrument(debug_span!("thread_lookup"))
            .await?;
        #[cfg(feature = "unstable-rest-resolve")]
        let posted = if let Some(body) = message.as_deref().filter(|body| !body.trim().is_empty()) {
            let rest_client = rest::RestClient::new(
                token,
                rest_endpoint.as_ref().map(crate::api::Endpoint::as_str),
                timeout,
                connect_timeout,
            )?;
            rest::post_reply(&rest_client, reference, body)
                .instrument(debug_span!("post_reply"))
                .await?
        } else {
            false
        };

        let result = graphql::resolve_thread(&gql, &thread_id)
            .instrument(debug_span!("resolve_thread"))
            .await;
        #[cfg(feature = "unstable-rest-resolve")]
        if posted {
            return result.map_err(|error| VkError::RequestContext {
                context: concat!(
                    "reply posted but resolution unconfirmed. ",
                    "Check the thread before retrying without --message"
                )
                .into(),
                source: Box::new(error),
            });
        }
        result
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
