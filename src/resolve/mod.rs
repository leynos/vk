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
/// When `transcript` is provided, each GraphQL request and response is
/// recorded to that file. If the transcript file cannot be opened, a warning
/// is logged and resolution continues without recording.
///
/// Returns [`VkError::RequestContext`] if an HTTP request fails.
/// Returns [`VkError::CommentNotFound`] if the comment cannot be located.
///
/// # Examples
///
/// Basic usage:
///
/// ```no_run
/// # use crate::{ref_parser::RepoInfo, resolve::{resolve_comment, CommentRef}, VkError};
/// # async fn run() -> Result<(), VkError> {
/// let repo = RepoInfo { owner: "octocat", name: "hello" };
/// resolve_comment(
///     "token",
///     CommentRef { repo: &repo, pull_number: 1, comment_id: 2 },
///     None,
/// ).await?;
/// # Ok(())
/// # }
/// ```
///
/// Resolving and posting a reply with transcript recording (requires
/// `unstable-rest-resolve`):
///
/// ```no_run
/// # use crate::{ref_parser::RepoInfo, resolve::{resolve_comment, CommentRef}, VkError};
/// use std::path::Path;
/// use std::time::Duration;
/// # async fn run() -> Result<(), VkError> {
/// let repo = RepoInfo { owner: "octocat", name: "hello" };
/// resolve_comment(
///     "token",
///     CommentRef { repo: &repo, pull_number: 1, comment_id: 2 },
///     Some(Path::new("graphql.jsonl")),
///     Some(String::from("Thanks")),
///     Duration::from_secs(10),
///     Duration::from_secs(5),
/// ).await?;
/// # Ok(())
/// # }
/// ```
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-rest-resolve")))]
pub async fn resolve_comment(
    token: &str,
    reference: CommentRef<'_>,
    transcript: Option<&Path>,
    #[cfg(feature = "unstable-rest-resolve")] message: Option<String>,
    #[cfg(feature = "unstable-rest-resolve")] timeout: Duration,
    #[cfg(feature = "unstable-rest-resolve")] connect_timeout: Duration,
) -> Result<(), VkError> {
    let span = debug_span!(
        "resolve_comment",
        owner = reference.repo.owner,
        repo = reference.repo.name,
        pull_number = reference.pull_number,
        comment_id = reference.comment_id
    );
    let _enter = span.enter();
    #[cfg(feature = "unstable-rest-resolve")]
    if let Some(body) = message.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        let rest_client = rest::RestClient::new(token, None, timeout, connect_timeout)?;
        rest::post_reply(&rest_client, reference, body)
            .instrument(debug_span!("post_reply"))
            .await?;
    }

    let gql = build_graphql_client(token, transcript)?;
    let thread_id = graphql::get_thread_id(&gql, reference)
        .instrument(debug_span!("thread_lookup"))
        .await?;
    graphql::resolve_thread(&gql, &thread_id)
        .instrument(debug_span!("resolve_thread"))
        .await?;
    Ok(())
}
