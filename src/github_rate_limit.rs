//! Classify GitHub rate limits from bounded HTTP response facts.
//!
//! This module owns the shared interpretation of status, headers, and the
//! response's top-level message. Each command keeps its own response policy.

use http::{HeaderMap, StatusCode};
use serde_json::Value;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Which GitHub allowance stopped the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LimitKind {
    /// The hourly allowance has no points left.
    Primary,
    /// A secondary rate limit applies.
    Secondary,
    /// GitHub did not identify the exhausted allowance.
    Unknown,
}

impl LimitKind {
    /// Return the stable name used in rate-limit diagnostics.
    ///
    /// For example, `LimitKind::Primary.as_str()` is `"primary"`.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::Unknown => "unspecified",
        }
    }
}

/// The earliest time suggested by GitHub for another request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wait {
    /// Wait this long after the response was received.
    For(Duration),
    /// Wait until the primary allowance resets.
    Until(SystemTime),
}

/// A rate limit and the response's optional wait instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RateLimit {
    /// The allowance that was exceeded.
    pub(crate) kind: LimitKind,
    /// The server's wait instruction, when it supplied a usable one.
    pub(crate) wait: Option<Wait>,
}

/// A GraphQL rate-limit refusal with a stable, human-readable retry hint.
#[derive(Debug, thiserror::Error)]
#[error(
    "GitHub {kind} rate limit (HTTP {status}){}",
    retry_after_seconds.map_or_else(
        || "; retry delay unspecified".to_owned(),
        |seconds| format!("; retry after {seconds} seconds"),
    )
)]
pub(crate) struct RateLimitError {
    /// HTTP status returned by GitHub.
    pub(crate) status: u16,
    /// Stable rate-limit name.
    pub(crate) kind: &'static str,
    /// Delay supplied by GitHub, when known.
    pub(crate) retry_after_seconds: Option<u64>,
}

impl RateLimitError {
    /// Bind a classified rate limit to its HTTP status and observation time.
    ///
    /// For example, a primary 403 with a 60-second wait reports `Some(60)`.
    pub(crate) fn new(status: u16, limit: RateLimit, observed: SystemTime) -> Self {
        Self {
            status,
            kind: limit.kind.as_str(),
            retry_after_seconds: limit.retry_after_seconds(observed),
        }
    }
}

impl RateLimit {
    /// Return the remaining delay in whole seconds for a response observed at `now`.
    ///
    /// For example, a `Wait::For` value of 30 seconds returns `Some(30)`.
    pub(crate) fn retry_after_seconds(self, now: SystemTime) -> Option<u64> {
        let duration = match self.wait? {
            Wait::For(duration) => duration,
            Wait::Until(reset) => reset.duration_since(now).unwrap_or_default(),
        };
        // Round up, so a fractional second never invites an early retry.
        Some(
            duration
                .as_secs()
                .saturating_add(u64::from(duration.subsec_nanos() > 0)),
        )
    }
}

/// Parse a server `Retry-After` instruction as seconds or an HTTP date.
///
/// `now` makes date-form tests deterministic and keeps the parser independent
/// of a transport or clock implementation.
///
/// For example, `retry-after: 30` returns a 30-second duration.
pub(crate) fn retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    let value = headers.get("retry-after")?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = httpdate::parse_http_date(value).ok()?;
    Some(date.duration_since(now).unwrap_or_default())
}

/// Classify a GitHub response using its status, headers, and bounded body.
///
/// A plain 403 remains a permission denial. A 200 response is a rate limit
/// only when a GraphQL error names one. The response body is read as JSON so
/// unrelated fields cannot make an ordinary error look like a rate limit.
///
/// For example, a 403 with `x-ratelimit-remaining: 0` is a primary limit.
pub(crate) fn classify(
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
    observed: SystemTime,
) -> Option<RateLimit> {
    let kind = limit_kind(status, headers, body)?;
    let wait = retry_after(headers, observed)
        .map(Wait::For)
        .or_else(|| match kind {
            LimitKind::Primary => reset_time(headers).map(Wait::Until),
            LimitKind::Secondary | LimitKind::Unknown => None,
        });
    Some(RateLimit { kind, wait })
}

/// Identify a refusal without interpreting its delay or reading a clock.
/// For example, a 429 remains a refusal even if its body could not be read.
pub(crate) fn limit_kind(
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
) -> Option<LimitKind> {
    if !matches!(
        status,
        StatusCode::OK | StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    ) {
        return None;
    }
    let remaining_is_zero = header_number::<u64>(headers, "x-ratelimit-remaining") == Some(0);
    let body_signal = body_limit_signal(status, body);
    let is_limited = match status {
        StatusCode::TOO_MANY_REQUESTS => true,
        StatusCode::FORBIDDEN => {
            remaining_is_zero || headers.contains_key("retry-after") || body_signal.is_some()
        }
        StatusCode::OK => body_signal.is_some(),
        _ => false,
    };
    if !is_limited {
        return None;
    }
    Some(if remaining_is_zero {
        LimitKind::Primary
    } else {
        body_signal.unwrap_or(LimitKind::Unknown)
    })
}

/// Read an unsigned decimal response header, permitting surrounding space.
fn header_number<T: std::str::FromStr>(headers: &HeaderMap, name: &str) -> Option<T> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

/// Interpret an epoch-second reset header as an absolute time.
fn reset_time(headers: &HeaderMap) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(header_number(
        headers,
        "x-ratelimit-reset",
    )?))
}

/// Read only the message fields that GitHub uses for rate-limit errors.
fn body_limit_signal(status: StatusCode, body: &[u8]) -> Option<LimitKind> {
    let answer: Value = serde_json::from_slice(body).ok()?;
    match status {
        StatusCode::OK => answer
            .get("errors")?
            .as_array()?
            .iter()
            .find_map(graphql_limit_kind),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            answer.get("message")?.as_str().and_then(message_limit_kind)
        }
        _ => None,
    }
}

/// Classify the rate-limit fields of one GraphQL error.
fn graphql_limit_kind(error: &Value) -> Option<LimitKind> {
    error
        .get("message")
        .and_then(Value::as_str)
        .and_then(message_limit_kind)
        .or_else(|| {
            (error.get("type").and_then(Value::as_str) == Some("RATE_LIMITED"))
                .then_some(LimitKind::Unknown)
        })
}

/// Recognize primary and secondary limits in a decoded GitHub message.
fn message_limit_kind(message: &str) -> Option<LimitKind> {
    let message = message.to_ascii_lowercase();
    if message.contains("secondary rate limit") {
        Some(LimitKind::Secondary)
    } else if message.contains("api rate limit exceeded") || message.contains("primary rate limit")
    {
        Some(LimitKind::Primary)
    } else if message.contains("rate limit") {
        Some(LimitKind::Unknown)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "github_rate_limit_tests.rs"]
mod tests;
