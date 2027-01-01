//! The order of one resolution, over a port.
//!
//! The thread is looked up before anything is written, a non-blank reply is
//! posted before the thread is resolved, and a failure after an acknowledged
//! reply is reported as its own outcome so the caller can warn against posting
//! twice.

use super::{CommentRef, ResolveOptions};
use crate::VkError;
use thiserror::Error;
use tracing::{Instrument, debug_span};

/// The GitHub operations one resolution needs.
pub(crate) trait ResolutionApi {
    /// Find the review thread that holds the comment.
    async fn thread_id(&self, reference: CommentRef<'_>) -> Result<String, VkError>;

    /// Post a reply to the comment.
    #[cfg(feature = "unstable-rest-resolve")]
    async fn reply(&self, reference: CommentRef<'_>, body: &str) -> Result<ReplyOutcome, VkError>;

    /// Mark the thread as resolved.
    async fn resolve(&self, thread_id: &str) -> Result<(), VkError>;
}

/// What became of a requested reply.
#[cfg(feature = "unstable-rest-resolve")]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum ReplyOutcome {
    /// GitHub acknowledged the reply.
    Posted,
    /// Nothing was posted: the body was blank or the target has gone.
    NotPosted,
}

/// Why a resolution failed, without any command-line wording.
#[derive(Debug, Error)]
pub enum ResolveError {
    /// An operation failed and no reply had been acknowledged.
    #[error(transparent)]
    Api(#[from] VkError),
    /// The reply is public, but the thread may still be unresolved.
    #[cfg(feature = "unstable-rest-resolve")]
    #[error("reply posted but resolution unconfirmed")]
    ReplyPostedResolutionUnconfirmed(#[source] Box<VkError>),
}

/// Resolve a pull request review comment and optionally post a reply.
///
/// The signature is the same in every build. A build with
/// `unstable-rest-resolve` replies with `options.message`; a blank one is
/// not sent. A failed lookup or reply stops the
/// resolution, and a reply whose target has gone does not.
///
/// Returns [`ResolveError::Api`] with [`VkError::CommentNotFound`] if the
/// comment cannot be located, or with the failure of any other operation made
/// before a reply was acknowledged.
///
/// # Examples
///
/// ```ignore
/// let api = GitHubResolution::connect("token", &options)?;
/// resolve_comment(&api, reference, &options).await?;
/// ```
pub(crate) async fn resolve_comment(
    api: &impl ResolutionApi,
    reference: CommentRef<'_>,
    options: &ResolveOptions<'_>,
) -> Result<(), ResolveError> {
    in_resolve_span(reference, resolve_in_order(api, reference, options)).await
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

/// Look up, optionally reply, then resolve.
async fn resolve_in_order(
    api: &impl ResolutionApi,
    reference: CommentRef<'_>,
    options: &ResolveOptions<'_>,
) -> Result<(), ResolveError> {
    let thread_id = api
        .thread_id(reference)
        .instrument(debug_span!("thread_lookup"))
        .await?;
    // This build has no reply to send, so nothing in the options applies here.
    #[cfg(not(feature = "unstable-rest-resolve"))]
    let _ = options;
    #[cfg(feature = "unstable-rest-resolve")]
    let reply = match options
        .message
        .as_deref()
        .filter(|body| !body.trim().is_empty())
    {
        Some(body) => {
            api.reply(reference, body)
                .instrument(debug_span!("post_reply"))
                .await?
        }
        None => ReplyOutcome::NotPosted,
    };

    let result = api
        .resolve(&thread_id)
        .instrument(debug_span!("resolve_thread"))
        .await;
    #[cfg(feature = "unstable-rest-resolve")]
    match reply {
        ReplyOutcome::Posted => {
            return result
                .map_err(|error| ResolveError::ReplyPostedResolutionUnconfirmed(Box::new(error)));
        }
        ReplyOutcome::NotPosted => {}
    }
    Ok(result?)
}

#[cfg(test)]
mod span_tests;
#[cfg(test)]
mod tests;
