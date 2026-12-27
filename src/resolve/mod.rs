//! Resolve pull request review comments via the GitHub API.
//!
//! This module coordinates REST and GraphQL helpers to optionally post a reply
//! and mark the comment's thread as resolved.

use crate::ref_parser::RepoInfo;
use crate::{VkError, api::GraphQLClient};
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

/// REST reply settings used when the experimental reply feature is enabled.
#[cfg(feature = "unstable-rest-resolve")]
pub struct ResolveOptions {
    /// Optional reply text posted before resolving the thread.
    pub message: Option<String>,
    /// Total deadline for posting the reply.
    pub timeout: Duration,
    /// Connection deadline for posting the reply.
    pub connect_timeout: Duration,
}

/// Resolve a pull request review comment and optionally post a reply.
///
/// Returns [`VkError::RequestContext`] if an HTTP request fails.
/// Returns [`VkError::CommentNotFound`] if the comment cannot be located.
///
/// # Examples
///
/// For example, resolving comment 2 first requires its enclosing thread identifier.
///
/// With `unstable-rest-resolve`, a message requests a reply as well as resolution.
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-rest-resolve")))]
pub async fn resolve_comment(
    token: &str,
    reference: CommentRef<'_>,
    #[cfg(feature = "unstable-rest-resolve")] options: ResolveOptions,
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
    if let Some(body) = options
        .message
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        let rest_client =
            rest::RestClient::new(token, None, options.timeout, options.connect_timeout)?;
        rest::post_reply(&rest_client, reference, body)
            .instrument(debug_span!("post_reply"))
            .await?;
    }

    let gql = GraphQLClient::new(token, None)?;
    let thread_id = graphql::get_thread_id(&gql, reference)
        .instrument(debug_span!("thread_lookup"))
        .await?;
    graphql::resolve_thread(&gql, &thread_id)
        .instrument(debug_span!("resolve_thread"))
        .await?;
    Ok(())
}
