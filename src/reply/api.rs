//! GitHub REST adapter for the reply use case.

use super::service::{ApiComment, Listing, PostAttempt, ReplyApi};
use super::{Comment, CommentKind, Failure, Reference};
use serde_json::{Value, json};
use transport::Transport;

mod pagination;
mod parse;

mod response;
#[cfg(test)]
mod tests;
mod transport;

use parse::{created_at, parse_comment, string_field};
use response::parse_response;
use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, SystemTime},
};
use tokio::time::Instant;

/// The representation and pagination facts for one read.
struct Read {
    /// Decoded representation.
    value: Value,
    /// Original headers used for pagination and the server reconciliation anchor.
    headers: http::HeaderMap,
}

/// Time sources supplied by the entry point for REST request budgets and retry hints.
#[derive(Clone, Copy)]
pub(crate) struct Clock {
    /// Monotonic time on the runtime's deadline clock.
    pub(crate) now: fn() -> Instant,
    /// Observation time for absolute retry dates and reset timestamps.
    pub(crate) wall: fn() -> SystemTime,
}

impl Clock {
    /// Reject invalid durations before dispatch, even on platforms with small clocks.
    fn request_deadline(self, timeout: Duration) -> Result<Instant, Failure> {
        (self.now)()
            .checked_add(timeout)
            .ok_or_else(|| Failure::usage("invalid_timeout"))
    }
}

/// A missing or malformed server date leaves no safe reconciliation anchor.
fn server_time(headers: &http::HeaderMap) -> Option<SystemTime> {
    httpdate::parse_http_date(headers.get(http::header::DATE)?.to_str().ok()?).ok()
}

/// Format the cutoff selected by the service without altering the window.
fn listing_since(listing: Listing) -> String {
    let Listing::Recent(date) = listing else {
        return String::new();
    };
    let start = chrono::DateTime::<chrono::Utc>::from(date);
    format!(
        "&since={}",
        start.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    )
}

/// A Hyper client bound to one token and one validated origin.
pub(crate) struct ReplyHttpApi {
    /// Bound REST client using the dedicated credential.
    client: Transport,
    /// Number of attempted REST requests, including failures.
    requests: AtomicU32,
    /// Maximum time allowed for an individual read or write.
    timeout: Duration,
    /// Shared time sources for request deadlines and response observations.
    clock: Clock,
}

impl ReplyHttpApi {
    /// Construct a client with the one configured credential.
    ///
    /// # Examples
    ///
    /// A loopback origin can be supplied by a process test to stub GitHub.
    pub(crate) fn new(
        token: &str,
        origin: &str,
        (timeout, connect_timeout): (Duration, Duration),
        clock: Clock,
    ) -> Result<Self, Failure> {
        clock.request_deadline(timeout)?;
        clock.request_deadline(connect_timeout)?;
        let client = Transport::new(token, origin, connect_timeout)?;
        Ok(Self {
            client,
            requests: AtomicU32::new(0),
            timeout,
            clock,
        })
    }

    /// Count attempted requests across all pages for the output adapter.
    pub(crate) fn requests(&self) -> u32 {
        self.requests.load(Ordering::Relaxed)
    }

    /// Most reads need only the representation.
    async fn get(&self, route: &str) -> Result<Value, Failure> {
        self.fetch(route).await.map(|read| read.value)
    }

    /// Keep the server timestamp paired with the exact response it describes.
    async fn fetch(&self, route: &str) -> Result<Read, Failure> {
        let deadline = self.clock.request_deadline(self.timeout)?;
        let request = self.client.request(route, None)?;
        self.requests.fetch_add(1, Ordering::Relaxed);
        let response = tokio::time::timeout_at(deadline, self.client.send(request))
            .await
            .map_err(|_| {
                Failure::new(
                    crate::reply::outcome::FailureClass::UpstreamUnavailable,
                    "network_timeout",
                )
            })??;
        let headers = response.headers().clone();
        let value = response::parse_read(response, deadline, (self.clock.wall)()).await?;
        Ok(Read { value, headers })
    }
}

/// Classify authoritative headers before polling a potentially stalled body.
async fn decode_post(
    response: http::Response<hyper::body::Incoming>,
    attempt: &PostAttempt<'_>,
    deadline: tokio::time::Instant,
    observed: SystemTime,
) -> Result<Value, Failure> {
    let status = response.status();
    if status == http::StatusCode::CREATED {
        attempt.accepted();
        return tokio::time::timeout_at(deadline, parse_response(response, observed))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| {
                Failure::unverified(
                    "post_response_invalid",
                    crate::reply::outcome::WriteState::Posted,
                )
            });
    }
    // A redirect may describe an accepted POST. Never follow Location.
    let Some(refusal) = response::refusal(status, response.headers(), &[], observed) else {
        return Err(Failure::unverified(
            "write_outcome_unknown",
            crate::reply::outcome::WriteState::Unknown,
        ));
    };
    // Only a 403 body can refine a header-only refusal to a secondary limit.
    if status != http::StatusCode::FORBIDDEN || refusal.retryable {
        return Err(refusal);
    }
    attempt.rejected(refusal);
    match tokio::time::timeout_at(deadline, parse_response(response, observed)).await {
        Ok(Err(error)) if error.retryable => Err(error),
        _ => Err(attempt
            .take_refusal()
            .unwrap_or_else(|| Failure::authentication("permission_denied"))),
    }
}

impl ReplyApi for ReplyHttpApi {
    /// Identify the configured posting credential.
    async fn identity(&self) -> Result<String, Failure> {
        self.get("/user")
            .await?
            .get("login")
            .and_then(Value::as_str)
            .filter(|login| super::valid_login(login))
            .map(str::to_owned)
            .ok_or_else(|| Failure::authentication("invalid_identity_response"))
    }

    /// Report a missing or mismatched target.
    async fn target(
        &self,
        reference: &Reference,
    ) -> Result<(Comment, Option<SystemTime>), Failure> {
        let route = target_route(reference, reference.comment_id);
        let target = self.fetch(&route).await?;
        Ok((
            parse_comment(&target.value, reference)?,
            server_time(&target.headers),
        ))
    }

    /// List all comments or the target server-time reconciliation window.
    async fn list(
        &self,
        reference: &Reference,
        number: u64,
        listing: Listing,
    ) -> Result<Vec<ApiComment>, Failure> {
        let mut comments = Vec::new();
        let since = listing_since(listing);
        for page in 1..=super::service::MAX_PAGES {
            let route = if reference.kind == CommentKind::Issue {
                format!(
                    "/repos/{}/issues/{number}/comments?per_page=100&page={page}{since}",
                    reference.repository
                )
            } else {
                format!(
                    "/repos/{}/pulls/{number}/comments?per_page=100&page={page}{since}",
                    reference.repository
                )
            };
            let response = self.fetch(&route).await?;
            let array = response.value.as_array().ok_or_else(|| {
                Failure::unverified(
                    "duplicate_check_incomplete",
                    crate::reply::outcome::WriteState::NotPosted,
                )
            })?;
            if array.len() > 100 {
                return Err(Failure::unverified(
                    "duplicate_check_incomplete",
                    crate::reply::outcome::WriteState::NotPosted,
                ));
            }
            for value in array {
                comments.push(stored_comment(value, reference)?);
            }
            if !pagination::has_next(&response.headers)? {
                return Ok(comments);
            }
        }
        Err(Failure::unverified(
            "duplicate_check_incomplete",
            crate::reply::outcome::WriteState::NotPosted,
        ))
    }

    /// Post a conversation or root-thread reply once.
    fn prepare_post(
        &self,
        reference: &Reference,
        target: &Comment,
        attempt: &PostAttempt<'_>,
    ) -> Result<impl std::future::Future<Output = Result<ApiComment, Failure>>, Failure> {
        let route = if reference.kind == CommentKind::Issue {
            format!(
                "/repos/{}/issues/{}/comments",
                reference.repository, target.number
            )
        } else {
            format!(
                "/repos/{}/pulls/{}/comments/{}/replies",
                reference.repository,
                target.number,
                target.root_id()
            )
        };
        let body = serde_json::to_vec(&json!({"body": attempt.body}))
            .map_err(|_| Failure::usage("invalid_body"))?;
        let request = self.client.request(&route, Some(body))?;
        let deadline = self.clock.request_deadline(self.timeout)?;
        Ok(async move {
            self.requests.fetch_add(1, Ordering::Relaxed);
            tracing::info!(stage = "post", write_state = "unknown", "dispatching reply");
            let response = tokio::time::timeout_at(deadline, self.client.send(request))
                .await
                .map_err(|_| {
                    Failure::unverified(
                        "write_outcome_unknown",
                        crate::reply::outcome::WriteState::Unknown,
                    )
                })??;
            let response = decode_post(response, attempt, deadline, (self.clock.wall)()).await?;
            let reply_url = recovery_url(&response, reference, target.number);
            stored_comment(&response, reference)
                .and_then(|stored| {
                    if stored.comment.number == target.number {
                        Ok(stored)
                    } else {
                        Err(Failure::target("target_mismatch"))
                    }
                })
                .map_err(|_| {
                    let failure = Failure::unverified(
                        "post_response_invalid",
                        crate::reply::outcome::WriteState::Posted,
                    );
                    failure.with_url(reply_url)
                })
        })
    }

    /// Fetch the newly posted comment by its returned identifier.
    async fn read_back(&self, reference: &Reference, id: u64) -> Result<ApiComment, Failure> {
        let route = target_route(reference, id);
        let response = self.get(&route).await?;
        stored_comment(&response, reference)
    }
}

/// Only report a recovery link tied to the intended discussion and returned ID.
fn recovery_url(value: &Value, reference: &Reference, number: u64) -> Option<String> {
    if parse::owner_number(value, reference).ok()? != number {
        return None;
    }
    let url = string_field(value, "html_url")?;
    let parsed = super::parse_reference(&url, None.into()).ok()?;
    let same_target = parsed
        .repository
        .eq_ignore_ascii_case(&reference.repository)
        && parsed.kind == reference.kind
        && parsed.number == Some(number);
    let same_id = value
        .get("id")
        .and_then(Value::as_u64)
        .is_none_or(|id| parsed.comment_id == id);
    (same_target && same_id).then_some(url)
}

/// Every reply returned to the caller needs a timestamp for response searches.
fn stored_comment(value: &Value, reference: &Reference) -> Result<ApiComment, Failure> {
    if !value.get("body").is_some_and(Value::is_string) {
        return Err(Failure::target("invalid_comment_body"));
    }
    Ok(ApiComment {
        created_at: created_at(value)?,
        comment: parse_comment(value, reference)?,
    })
}

/// Select the appropriate comment lookup endpoint.
fn target_route(reference: &Reference, id: u64) -> String {
    if reference.kind == CommentKind::Issue {
        format!("/repos/{}/issues/comments/{id}", reference.repository)
    } else {
        format!("/repos/{}/pulls/comments/{id}", reference.repository)
    }
}
