//! Create event subscriptions and interpret GitHub's refusals.
//!
//! One subscription covers one pull request and a set of event types.
//! Creating it is idempotent: GitHub returns the active subscription for the
//! same pull request and types instead of making another.

use std::time::Duration;

use http::{Response, StatusCode};
use hyper::body::Bytes;
use serde::Deserialize;
use serde_json::json;

use crate::watch::api::{ApiClient, ApiError, Secret};
use crate::watch::budget::is_rate_limited;
use crate::watch::http::{HttpError, HttpPort};
use crate::watch::reducer::StreamLoss;

/// Events that are a reason to read the pull request again.
const EVENT_TYPES: [&str; 3] = [
    "com.github.pull_request.check_suite.status.changed.v1",
    "com.github.pull_request.head.changed.v1",
    "com.github.pull_request.state.changed.v1",
];
/// Longest subscription identifier accepted.
const MAX_ID_LENGTH: usize = 128;
/// What GitHub says, in any letter case, to an account outside the preview.
const NOT_ENABLED_MESSAGE: &str = "event subscriptions are not enabled for this account";

/// The identifier of a subscription, safe to place in a request path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SubscriptionId(String);

impl SubscriptionId {
    /// Accept an identifier made only of characters that cannot change the
    /// path it is placed in.
    fn parse(text: &str) -> Option<Self> {
        let is_safe =
            |character: char| character.is_ascii_alphanumeric() || "-_".contains(character);
        let is_valid = !text.is_empty() && text.len() <= MAX_ID_LENGTH && text.chars().all(is_safe);
        is_valid.then(|| Self(text.to_owned()))
    }

    /// Path of the subscription's event stream.
    pub(crate) fn events_path(&self) -> String {
        format!("/event-subscriptions/{}/events", self.0)
    }
}

/// Why a subscription or a stream could not be had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Asking again will not help.
    Final(StreamLoss),
    /// Asking again later may help.
    Retry {
        /// Why there is no stream for now.
        loss: StreamLoss,
        /// The pause GitHub asked for, when it asked for one.
        after: Option<Duration>,
    },
}

impl Refusal {
    /// A refusal that may pass, with no pause asked for.
    pub(crate) const fn retry(loss: StreamLoss) -> Self {
        Self::Retry { loss, after: None }
    }
}

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::Http(HttpError::Timeout | HttpError::Transport) => {
                Self::retry(StreamLoss::Disconnected)
            }
            ApiError::InvalidRequest => Self::Final(StreamLoss::InvalidRequest),
            ApiError::Http(HttpError::BodyTooLarge) => Self::Final(StreamLoss::Protocol),
            ApiError::Deferred(_) => Self::retry(StreamLoss::Deferred),
        }
    }
}

/// The parts of an error reply that tell refusals apart.
#[derive(Debug, Default, Deserialize)]
struct ErrorReply {
    /// Human-readable message.
    #[serde(default)]
    message: String,
    /// Itemized errors, present when a field was invalid.
    #[serde(default)]
    errors: Vec<ErrorItem>,
}

/// One itemized error.
#[derive(Debug, Default, Deserialize)]
struct ErrorItem {
    /// What the error is about.
    #[serde(default)]
    resource: String,
    /// Stable error code.
    #[serde(default)]
    code: String,
}

impl ErrorReply {
    /// Read the reply, treating anything unreadable as saying nothing.
    fn of(response: &Response<Bytes>) -> Self {
        serde_json::from_slice(response.body()).unwrap_or_default()
    }

    /// Whether this is exactly the refusal given to an account that is not
    /// enrolled in the preview. A permission or rate-limit refusal is not.
    fn is_preview_not_enabled(&self) -> bool {
        let is_itemized = self
            .errors
            .iter()
            .any(|item| item.resource == "EventSubscription" && item.code == "not_enabled");
        is_itemized || self.message.to_lowercase().contains(NOT_ENABLED_MESSAGE)
    }
}

/// The pause a `retry-after` header asks for.
fn retry_after(response: &Response<Bytes>) -> Option<Duration> {
    response
        .headers()
        .get("retry-after")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
        .map(Duration::from_secs)
}

/// Interpret a reply that is neither a subscription nor a stream.
pub(crate) fn refusal(response: &Response<Bytes>) -> Refusal {
    let status = response.status();
    // A server error may carry its own `Retry-After`; the listener waits the
    // longer of that and its own backoff.
    let is_passing = is_rate_limited(response)
        || status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error();
    if is_passing {
        return Refusal::Retry {
            loss: StreamLoss::Disconnected,
            after: retry_after(response),
        };
    }
    let reply = ErrorReply::of(response);
    Refusal::Final(match status {
        StatusCode::FORBIDDEN if reply.is_preview_not_enabled() => StreamLoss::NotEnabled,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => StreamLoss::Forbidden,
        StatusCode::NOT_FOUND => StreamLoss::NotFound,
        // An invalid field is itemized; a full quota is not.
        StatusCode::UNPROCESSABLE_ENTITY if reply.errors.is_empty() => {
            StreamLoss::SubscriptionLimit
        }
        _ => StreamLoss::Protocol,
    })
}

/// The part of a subscription that is used.
#[derive(Debug, Deserialize)]
struct SubscriptionReply {
    /// Identifier of the subscription.
    id: String,
}

/// Create, or find, the subscription for the pull request at `resource_url`.
///
/// # Errors
///
/// Returns the [`Refusal`] when GitHub does not return a subscription.
pub(crate) async fn subscribe<H: HttpPort>(
    api: &ApiClient<'_, H>,
    token: &Secret,
    resource_url: &str,
) -> Result<SubscriptionId, Refusal> {
    let body = json!({ "resource_url": resource_url, "event_types": EVENT_TYPES });
    let response = api.post("/event-subscriptions", token, &body).await?;
    if !response.status().is_success() {
        return Err(refusal(&response));
    }
    serde_json::from_slice::<SubscriptionReply>(response.body())
        .ok()
        .and_then(|reply| SubscriptionId::parse(&reply.id))
        .ok_or(Refusal::Final(StreamLoss::Protocol))
}

#[cfg(test)]
#[path = "subscription_tests.rs"]
mod tests;
