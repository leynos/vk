//! GitHub REST adapter for the reply use case.

use super::service::{ApiComment, PostAttempt, ReplyApi};
use super::{Comment, CommentKind, Failure, Reference};
use http::header::{ACCEPT, HeaderName};
use octocrab::Octocrab;
use serde_json::{Value, json};

mod parse;
mod response;

use parse::{created_at, parse_comment, string_field};
use response::parse_response;
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

/// An octocrab client bound to one token and one validated origin.
pub(crate) struct ReplyHttpApi {
    /// Bound REST client using the dedicated credential.
    client: Octocrab,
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
        let mut builder = Octocrab::builder()
            .base_uri(origin)
            .map_err(|_| Failure::usage("invalid_api_origin"))?;
        builder = builder
            .personal_token(token.to_owned())
            .add_header(
                HeaderName::from_static("x-github-api-version"),
                "2022-11-28".to_owned(),
            )
            .add_header(ACCEPT, "application/vnd.github+json".to_owned())
            .set_connect_timeout(Some(connect_timeout))
            .set_read_timeout(Some(timeout))
            .set_write_timeout(Some(timeout));
        let client = builder
            .build()
            .map_err(|_| Failure::new("failed", "client_initialization_failed", 1))?;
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
        let response = self
            .client
            ._get(route)
            .await
            .map_err(|_| Failure::new("upstream_unavailable", "network_error", 7))?;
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
        attempt.dispatched();
        self.requests.fetch_add(1, Ordering::Relaxed);
        let deadline = tokio::time::Instant::now() + self.timeout;
        let response = tokio::time::timeout_at(
            deadline,
            self.client
                ._post(route, Some(&json!({"body": attempt.body}))),
        )
        .await
        .map_err(|_| Failure::unverified("write_outcome_unknown", "unknown"))?
        .map_err(|_| Failure::unverified("write_outcome_unknown", "unknown"))?;
        if response.status().is_server_error() {
            return Err(Failure::unverified("write_outcome_unknown", "unknown"));
        }
        let is_created = response.status().as_u16() == 201;
        if is_created {
            attempt.created();
        }
        if response.status().is_success() && !is_created {
            return Err(Failure::unverified("unexpected_post_status", "unknown"));
        }
        tokio::time::timeout_at(deadline, parse_response(response))
            .await
            .unwrap_or_else(|_| Err(Failure::new("upstream_unavailable", "network_timeout", 7)))
            .map_err(|failure| {
                if is_created {
                    return Failure::unverified("post_response_invalid", "posted");
                }
                if failure.class == "upstream_unavailable" {
                    Failure::unverified("write_outcome_unknown", "unknown")
                } else {
                    failure
                }
            })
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
