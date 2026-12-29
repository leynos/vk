//! REST helpers for replying to review comments.
//!
//! The reply path is served by [`octocrab`], whose builder supplies the
//! authentication and base-URI plumbing previously hand-rolled on `reqwest`.
//! Only the raw `_post` route is used, so status-code handling stays under
//! `vk`'s control: a 404 is non-fatal (warn and continue), and any other
//! non-2xx status is fatal.

use super::{
    CommentRef,
    rest_invariants::{ReplyStatus, classify_reply_status, normalize_api_base_url},
    rest_metrics::{ReplyAttemptOutcome, record_reply_attempt},
};
use crate::{VkError, boxed::BoxedStr};
use http::header::{ACCEPT, HeaderName};
use octocrab::Octocrab;
use octocrab::service::middleware::{
    auth_header::AuthHeaderLayer, base_uri::BaseUriLayer, extra_headers::ExtraHeadersLayer,
};
use serde_json::json;
use std::time::{Duration, Instant};
use tracing::warn;

#[cfg(test)]
mod tests;

/// GitHub REST client configuration.
///
/// Wraps an [`Octocrab`] instance built from the resolved base URI and the
/// caller's authentication token.
pub(crate) struct RestClient {
    /// Configured Octocrab transport.
    client: Octocrab,
    /// Total deadline applied to each reply request.
    timeout: Duration,
}

impl RestClient {
    /// Create a REST client targeting the provided `api` base URL.
    ///
    /// The command supplies a validated override or selects public GitHub.
    /// Plain `http://` loopback addresses are accepted so tests can redirect the
    /// client at a local stub server.
    ///
    /// Authorization is set only when `token` is non-empty, preserving
    /// anonymous access. The `connect_timeout` maps directly onto octocrab's
    /// connect timeout. [`post_reply`] owns the complete reply-operation
    /// deadline, so no competing per-read or per-write timeout can replace its
    /// established error context.
    ///
    /// Returns [`VkError::RequestContext`] when the base URI cannot be parsed or
    /// the client cannot be built.
    pub(crate) fn new(
        token: &str,
        api: Option<&str>,
        timeout: Duration,
        connect_timeout: Duration,
    ) -> Result<Self, VkError> {
        let base = api.unwrap_or("https://api.github.com");
        let base = normalize_api_base_url(base)
            .parse::<http::Uri>()
            .map_err(|e| VkError::RequestContext {
                context: "parse API base URL".boxed(),
                source: Box::new(e),
            })?;
        let authorization = (!token.is_empty())
            .then(|| crate::github_request::bearer(token))
            .transpose()
            .map_err(|e| VkError::RequestContext {
                context: "parse Authorization header".boxed(),
                source: Box::new(e),
            })?;
        // The default builder appends extra user agents after "octocrab".
        // Supply exactly one through the same middleware on a private pool.
        let headers = vec![
            (
                http::header::USER_AGENT,
                http::HeaderValue::from_static(crate::github_request::USER_AGENT_VALUE),
            ),
            (
                HeaderName::from_static("x-github-api-version"),
                http::HeaderValue::from_static(crate::github_request::API_VERSION),
            ),
            (
                ACCEPT,
                http::HeaderValue::from_static("application/vnd.github+json"),
            ),
        ];
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_native_roots()
            .map_err(|source| VkError::RequestContext {
                context: "load native certificate roots".boxed(),
                source: Box::new(source),
            })?
            .https_or_http()
            .enable_http1()
            .build();
        let Ok(client) = octocrab::OctocrabBuilder::new_empty()
            .with_service(crate::github_request::write_pool::<octocrab::OctoBody>(
                https,
                connect_timeout,
            ))
            .with_layer(&ExtraHeadersLayer::new(std::sync::Arc::new(headers)))
            .with_layer(&BaseUriLayer::new(base.clone()))
            .with_layer(&AuthHeaderLayer::new(authorization, base.clone(), base))
            .with_auth(octocrab::AuthState::None)
            .build();
        Ok(Self { client, timeout })
    }
}

/// Post a reply to a review comment using the REST API.
///
/// A 404 response is treated as non-fatal: the original comment is assumed to
/// have gone away, so the caller continues to resolve the thread. Any other
/// non-2xx status is mapped to [`VkError::RequestContext`], whose message names
/// the reply route and the failing status.
/// Returns true only when the server acknowledged the reply. An empty body
/// or a missing target returns false.
pub(crate) async fn post_reply(
    rest: &RestClient,
    reference: CommentRef<'_>,
    body: &str,
) -> Result<bool, VkError> {
    let body = body.trim();
    if body.is_empty() {
        // Avoid GitHub 422s by skipping empty replies.
        return Ok(false);
    }

    let route = format!(
        "/repos/{}/{}/pulls/{}/comments/{}/replies",
        reference.repo.owner, reference.repo.name, reference.pull_number, reference.comment_id
    );
    let started_at = Instant::now();
    let response = tokio::time::timeout(
        rest.timeout,
        rest.client
            ._post(route.as_str(), Some(&json!({ "body": body }))),
    )
    .await;
    let attempt = match response {
        Ok(Ok(response)) => ReplyAttemptOutcome::Response {
            status: response.status(),
            result: classify_reply_status(response.status()),
        },
        Ok(Err(error)) => ReplyAttemptOutcome::TransportFailure(Box::new(error)),
        Err(error) => ReplyAttemptOutcome::Timeout(error),
    };
    record_reply_attempt(started_at, &attempt);
    reply_result(attempt, reference, &route)
}

/// Preserve a missing target as a warning while keeping transport causes.
fn reply_result(
    attempt: ReplyAttemptOutcome,
    reference: CommentRef<'_>,
    route: &str,
) -> Result<bool, VkError> {
    match attempt {
        ReplyAttemptOutcome::Response {
            result: ReplyStatus::Success,
            ..
        } => Ok(true),
        ReplyAttemptOutcome::Response {
            result: ReplyStatus::NotFound,
            ..
        } => {
            warn!(
                route = %route,
                owner = reference.repo.owner,
                repo = reference.repo.name,
                pull_number = reference.pull_number,
                comment_id = reference.comment_id,
                state = "not_found",
                "reply target not found"
            );
            // Treat missing original comment as non-fatal: continue to resolve.
            Ok(false)
        }
        ReplyAttemptOutcome::Response {
            status,
            result: ReplyStatus::Failure,
        } => Err(VkError::RequestContext {
            context: format!("post reply to {route}").boxed(),
            source: Box::new(std::io::Error::other(format!(
                "unexpected HTTP status {status}"
            ))),
        }),
        ReplyAttemptOutcome::TransportFailure(source) => Err(VkError::RequestContext {
            context: "post reply".boxed(),
            source,
        }),
        ReplyAttemptOutcome::Timeout(error) => Err(VkError::RequestContext {
            context: format!("post reply to {route}").boxed(),
            source: Box::new(error),
        }),
    }
}
