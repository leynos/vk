//! Resolve pull request review comments via the GitHub API.
//!
//! This module coordinates REST and GraphQL helpers to optionally post a reply
//! and mark the comment's thread as resolved.

use crate::api::GraphqlExecutor;
use crate::identifiers::{CommentId, ResourceNumber};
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
pub(crate) struct CommentRef<'a> {
    /// Repository containing the comment.
    pub(crate) repo: &'a RepoInfo,
    /// Pull-request number containing the comment.
    pub(crate) pull_number: ResourceNumber,
    /// Database identifier of the comment.
    pub(crate) comment_id: CommentId,
}

/// Optional REST reply and its connection and total request budgets.
#[cfg(feature = "unstable-rest-resolve")]
pub(crate) struct ReplyOptions {
    /// Body to post before resolving the thread.
    pub(crate) message: Option<String>,
    /// Total HTTP request budget.
    pub(crate) timeout: Duration,
    /// Connection establishment budget.
    pub(crate) connect_timeout: Duration,
}

/// Resolve a pull request review comment and optionally post a reply.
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
/// # use crate::identifiers::{CommentId, ResourceNumber};
/// # async fn run() -> Result<(), VkError> {
/// let repo = RepoInfo::new("octocat", "hello").expect("valid repository");
/// let pull_number = ResourceNumber::parse(1).expect("valid pull request number");
/// let comment_id = CommentId::parse(2).expect("valid comment ID");
/// #[cfg(not(feature = "unstable-rest-resolve"))]
/// resolve_comment("token", CommentRef { repo: &repo, pull_number, comment_id }).await?;
/// # Ok(())
/// # }
/// ```
///
/// Resolving and posting a reply (requires `unstable-rest-resolve`):
///
/// ```no_run
/// # use crate::{ref_parser::RepoInfo, resolve::{resolve_comment, CommentRef, ReplyOptions}, VkError};
/// # use crate::identifiers::{CommentId, ResourceNumber};
/// use std::time::Duration;
/// # async fn run() -> Result<(), VkError> {
/// let repo = RepoInfo::new("octocat", "hello").expect("valid repository");
/// resolve_comment(
///     "token",
///     CommentRef {
///         repo: &repo,
///         pull_number: ResourceNumber::parse(1).expect("valid pull request number"),
///         comment_id: CommentId::parse(2).expect("valid comment ID"),
///     },
///     ReplyOptions {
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
    reference: CommentRef<'_>,
    #[cfg(feature = "unstable-rest-resolve")] reply: ReplyOptions,
) -> Result<(), VkError> {
    let span = debug_span!(
        "resolve_comment",
        owner = reference.repo.owner,
        repo = reference.repo.name,
        pull_number = reference.pull_number.get(),
        comment_id = reference.comment_id.get()
    );
    async move {
        #[cfg(feature = "unstable-rest-resolve")]
        if let Some(body) = reply
            .message
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
        {
            let rest_client =
                rest::RestClient::new(token, None, reply.timeout, reply.connect_timeout)?;
            rest::post_reply(&rest_client, reference, body)
                .instrument(debug_span!("post_reply"))
                .await?;
        }

        let gql = GraphQLClient::new(token, None)?;
        resolve_with(&gql, reference).await
    }
    .instrument(span)
    .await
}

/// Resolve the comment's thread through any GraphQL executor.
///
/// This performs only the GraphQL lookup and mutation. Callers using the App
/// identity must refuse `--message` before reaching this function so a reply is
/// never posted as the App.
pub(crate) async fn resolve_with<E: GraphqlExecutor + ?Sized>(
    gql: &E,
    reference: CommentRef<'_>,
) -> Result<(), VkError> {
    let span = debug_span!(
        "resolve_with",
        owner = reference.repo.owner,
        repo = reference.repo.name,
        pull_number = reference.pull_number.get(),
        comment_id = reference.comment_id.get()
    );
    async move {
        let thread_id = graphql::get_thread_id_with(gql, reference)
            .instrument(debug_span!("thread_lookup"))
            .await?;
        graphql::resolve_thread(gql, &thread_id)
            .instrument(debug_span!("resolve_thread"))
            .await?;
        Ok(())
    }
    .instrument(span)
    .await
}
