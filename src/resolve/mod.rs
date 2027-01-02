//! Resolve pull request review comments via the GitHub API.
//!
//! [`resolve_comment`] optionally posts a reply and marks the comment's thread
//! as resolved, through the [`ResolutionApi`] port that [`GitHubResolution`]
//! serves with GraphQL and REST.

use crate::ref_parser::RepoInfo;
use std::path::Path;

#[cfg(feature = "unstable-rest-resolve")]
use std::time::Duration;

mod app;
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

pub(crate) use app::AppResolution;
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
///
/// When `transcript` is provided, entry contents depend on the authentication
/// mode. With personal authentication, each GraphQL request and up to 500
/// characters of the response body (with `...` appended when truncated) is
/// recorded. With App authentication, each entry records only the operation
/// name and HTTP status. A transport failure, including a response-body read
/// failure after headers arrive, produces no entry for that attempt. If the
/// transcript file cannot be opened, a warning is logged (visible when
/// `RUST_LOG` enables warnings) and resolution continues without recording.
#[derive(Debug)]
pub struct ResolveOptions<'a> {
    /// Optional path for recording GraphQL transcript entries as JSON Lines.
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
