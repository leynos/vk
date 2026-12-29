//! Resolve pull request review comments via the GitHub API.
//!
//! [`resolve_comment`] optionally posts a reply and marks the comment's thread
//! as resolved, through the [`ResolutionApi`] port that [`GitHubResolution`]
//! serves with GraphQL and REST.

use crate::api::GraphqlExecutor;
use crate::ref_parser::RepoInfo;
use crate::{VkError, api::build_graphql_client};
use std::path::Path;
use tracing::{Instrument, debug_span};

#[cfg(feature = "unstable-rest-resolve")]
use std::time::Duration;

mod flow;
mod github;
mod graphql;
#[cfg(feature = "unstable-rest-resolve")]
mod rest;
#[cfg(feature = "unstable-rest-resolve")]
mod rest_invariants;
#[cfg(feature = "unstable-rest-resolve")]
mod rest_metrics;
#[cfg(test)]
mod span_suspension_tests;

#[cfg(feature = "unstable-rest-resolve")]
pub(crate) use flow::ReplyOutcome;
pub(crate) use flow::{ResolutionApi, ResolveError, resolve_comment};
pub(crate) use github::GitHubResolution;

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
///         message: None,
///         timeout: Duration::from_secs(10),
///         connect_timeout: Duration::from_secs(5),
///     }
/// };
/// resolve_comment(
///     "token",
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
///     CommentRef { repo: &repo, pull_number: 1, comment_id: 2 },
///     ResolveOptions {
///         transcript: Some(Path::new("graphql.jsonl")),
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
    options: ResolveOptions<'_>,
) -> Result<(), VkError> {
    let span = debug_span!(
        "resolve_comment",
        owner = reference.repo.owner,
        repo = reference.repo.name,
        pull_number = reference.pull_number,
        comment_id = reference.comment_id
    );
    async move {
        #[cfg(feature = "unstable-rest-resolve")]
        let ResolveOptions {
            transcript,
            message,
            timeout,
            connect_timeout,
        } = options;
        #[cfg(not(feature = "unstable-rest-resolve"))]
        let ResolveOptions { transcript } = options;
        #[cfg(feature = "unstable-rest-resolve")]
        if let Some(body) = message.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            let rest_client = rest::RestClient::new(token, None, timeout, connect_timeout)?;
            rest::post_reply(&rest_client, reference, body)
                .instrument(debug_span!("post_reply"))
                .await?;
        }

        let gql = build_graphql_client(token, transcript)?;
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
        pull_number = reference.pull_number,
        comment_id = reference.comment_id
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
