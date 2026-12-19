//! GitHub REST adapter for the reply use case.

use super::service::{ApiComment, PostAttempt, ReplyApi};
use super::{Comment, CommentKind, Failure, Reference};
use serde_json::{Value, json};
use transport::Transport;

mod parse;
mod response;
mod transport;

use parse::{created_at, parse_comment, string_field};
use response::parse_response;
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

/// A Hyper client bound to one token and one validated origin.
pub(crate) struct ReplyHttpApi {
    /// Bound REST client using the dedicated credential.
    client: Transport,
    /// Number of attempted REST requests, including failures.
    requests: AtomicU32,
    /// Server timestamp of the target response, used for bounded reconciliation.
    target_date: OnceLock<String>,
    /// Maximum time allowed for an individual read or write.
    timeout: Duration,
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
        timeout: Duration,
        connect_timeout: Duration,
    ) -> Result<Self, Failure> {
        let client = Transport::new(token, origin, connect_timeout)?;
        Ok(Self {
            client,
            requests: AtomicU32::new(0),
            target_date: OnceLock::new(),
            timeout,
        })
    }

    /// Bound response decoding and connection setup under the same request timer.
    async fn get(&self, route: &str) -> Result<Value, Failure> {
        tokio::time::timeout(self.timeout, self.fetch(route, None))
            .await
            .map_err(|_| Failure::new("upstream_unavailable", "network_timeout", 7))?
    }

    /// Only the target read supplies the time anchor. Preflight and older pages
    /// must never shift the reconciliation window.
    async fn fetch(&self, route: &str, date: Option<&OnceLock<String>>) -> Result<Value, Failure> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let response = self.client.send(self.client.request(route, None)?).await?;
        if let Some(anchor) = date
            && let Some(header) = response
                .headers()
                .get(http::header::DATE)
                .and_then(|value| value.to_str().ok())
        {
            anchor.get_or_init(|| header.to_owned());
        }
        parse_response(response).await
    }

    /// Send the sole write and preserve uncertainty after dispatch.
    async fn post_json(&self, route: &str, attempt: &PostAttempt<'_>) -> Result<Value, Failure> {
        let body = serde_json::to_vec(&json!({"body": attempt.body}))
            .map_err(|_| Failure::usage("invalid_body"))?;
        let request = self.client.request(route, Some(body))?;
        self.requests.fetch_add(1, Ordering::Relaxed);
        let deadline = tokio::time::Instant::now() + self.timeout;
        attempt.dispatched();
        let response = tokio::time::timeout_at(deadline, self.client.send(request))
            .await
            .map_err(|_| Failure::unverified("write_outcome_unknown", "unknown"))??;
        decode_post(response, attempt, deadline).await
    }
}

/// Classify authoritative headers before polling a potentially stalled body.
async fn decode_post(
    response: http::Response<hyper::body::Incoming>,
    attempt: &PostAttempt<'_>,
    deadline: tokio::time::Instant,
) -> Result<Value, Failure> {
    let status = response.status();
    if status == http::StatusCode::CREATED {
        attempt.created();
        return tokio::time::timeout_at(deadline, parse_response(response))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| Failure::unverified("post_response_invalid", "posted"));
    }
    if status.is_redirection() {
        return Err(Failure::new(
            "upstream_unavailable",
            "unexpected_redirect",
            7,
        ));
    }
    let Some(refusal) = response::refusal(status, response.headers(), &[]) else {
        return Err(Failure::unverified("write_outcome_unknown", "unknown"));
    };
    // Only a 403 body can refine a header-only refusal to a secondary limit.
    if status != http::StatusCode::FORBIDDEN || refusal.retryable {
        return Err(refusal);
    }
    attempt.refused(refusal);
    match tokio::time::timeout_at(deadline, parse_response(response)).await {
        Ok(Err(error)) if error.retryable => Err(error),
        _ => Err(attempt
            .take_refusal()
            .unwrap_or_else(|| Failure::authentication("permission_denied"))),
    }
}

impl ReplyApi for ReplyHttpApi {
    fn requests(&self) -> u32 {
        self.requests.load(Ordering::Relaxed)
    }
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
    async fn target(&self, reference: &Reference) -> Result<Comment, Failure> {
        let route = target_route(reference, reference.comment_id);
        let target =
            tokio::time::timeout(self.timeout, self.fetch(&route, Some(&self.target_date)))
                .await
                .map_err(|_| Failure::new("upstream_unavailable", "network_timeout", 7))??;
        parse_comment(&target, reference)
    }

    /// List all comments or the target server-time reconciliation window.
    async fn list(
        &self,
        reference: &Reference,
        number: u64,
        recent: bool,
    ) -> Result<Vec<ApiComment>, Failure> {
        let mut comments = Vec::new();
        let since = if recent {
            let date = self
                .target_date
                .get()
                .ok_or_else(|| Failure::unverified("write_outcome_unknown", "unknown"))?;
            let timestamp = chrono::DateTime::parse_from_rfc2822(date)
                .map_err(|_| Failure::unverified("write_outcome_unknown", "unknown"))?;
            format!(
                "&since={}",
                (timestamp - chrono::Duration::seconds(60))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            )
        } else {
            String::new()
        };
        for page in 1..=20 {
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
            let response = self.get(&route).await?;
            let array = response
                .as_array()
                .ok_or_else(|| Failure::unverified("duplicate_check_incomplete", "not_posted"))?;
            for value in array {
                comments.push(stored_comment(value, reference)?);
            }
            if array.len() < 100 {
                return Ok(comments);
            }
        }
        Err(Failure::unverified(
            "duplicate_check_incomplete",
            "not_posted",
        ))
    }

    /// Post a conversation or root-thread reply once.
    async fn post(
        &self,
        reference: &Reference,
        target: &Comment,
        attempt: &PostAttempt<'_>,
    ) -> Result<ApiComment, Failure> {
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
        let response = self.post_json(&route, attempt).await?;
        let reply_url = string_field(&response, "html_url").filter(|url| {
            super::parse_reference(url, None.into()).is_ok_and(|parsed| {
                parsed.repository == reference.repository && parsed.kind == reference.kind
            })
        });
        stored_comment(&response, reference).map_err(|_| {
            let mut failure = Failure::unverified("post_response_invalid", "posted");
            failure.reply_url = reply_url;
            failure
        })
    }

    /// Fetch the newly posted comment by its returned identifier.
    async fn read_back(&self, reference: &Reference, id: u64) -> Result<ApiComment, Failure> {
        let route = target_route(reference, id);
        let response = self.get(&route).await?;
        stored_comment(&response, reference)
    }
}

/// Every reply returned to the caller needs a timestamp for response searches.
fn stored_comment(value: &Value, reference: &Reference) -> Result<ApiComment, Failure> {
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
