//! Safe diagnostics for App-authenticated GraphQL requests.
//!
//! GitHub error replies can echo request material. App-facing errors therefore
//! classify the response without quoting its raw text, and transcripts record
//! only the GraphQL operation and status.

use std::fmt;

use serde::de::DeserializeOwned;
use serde_json::Value;

use super::api::ApiError;
use super::budget::DeferralReason;
use super::http::HttpError;
use super::permissions::{Permission, describe};
use crate::VkError;

/// Why an App GraphQL request failed, without retaining response text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppRequestCause {
    /// The request did not finish before its deadline.
    Timeout,
    /// The connection failed or was interrupted.
    Transport,
    /// The response body exceeded the collection bound.
    BodyTooLarge,
    /// The request could not be built.
    InvalidRequest,
    /// The shared request budget deferred the request without sending it.
    Deferred(DeferralReason),
    /// GitHub rejected the App installation credentials.
    Unauthorized,
    /// GitHub refused the operation for missing permission.
    PermissionDenied,
    /// GitHub could not find the repository or resource.
    NotFound,
    /// GitHub rate-limited the operation.
    RateLimited,
    /// GitHub returned a server error status.
    ServerError(u16),
    /// GitHub returned another non-success HTTP status.
    HttpStatus(u16),
    /// GitHub returned GraphQL errors that fit no narrower cause.
    GraphqlErrors(usize),
    /// The response could not be decoded as the expected GraphQL shape.
    InvalidResponse,
    /// A successful GraphQL response carried no data.
    EmptyData,
}

impl fmt::Display for AppRequestCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => formatter.write_str("the request timed out"),
            Self::Transport => formatter.write_str("the request could not reach GitHub"),
            Self::BodyTooLarge => formatter.write_str("the response body exceeded the allowed size"),
            Self::InvalidRequest => formatter.write_str("the request could not be built"),
            Self::Deferred(reason) => write!(
                formatter,
                "the shared request budget deferred the request ({})",
                reason.as_str()
            ),
            Self::Unauthorized => formatter.write_str("GitHub rejected the App installation credentials"),
            Self::PermissionDenied => formatter.write_str("GitHub refused the operation"),
            Self::NotFound => formatter.write_str(
                "GitHub could not find the repository or resource; the installation may not have access",
            ),
            Self::RateLimited => formatter.write_str(
                "GitHub rate-limited the request; the shared budget recorded the cooldown",
            ),
            Self::ServerError(status) => write!(formatter, "GitHub returned server error HTTP {status}"),
            Self::HttpStatus(status) => write!(formatter, "GitHub returned HTTP {status}"),
            Self::GraphqlErrors(count) => write!(formatter, "GitHub returned {count} GraphQL error(s)"),
            Self::InvalidResponse => formatter.write_str("GitHub returned an unexpected GraphQL response"),
            Self::EmptyData => formatter.write_str("GitHub returned no GraphQL data"),
        }
    }
}

/// Whether an App request failed outright or may have applied a mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppRequestKind {
    /// The operation failed and had no write effect.
    Failed,
    /// The mutation response was lost, so GitHub may have applied it.
    MutationUncertain,
}

/// A sanitized App request failure with its operation and relevant scope.
#[derive(Debug)]
pub(crate) struct AppRequestError {
    /// GraphQL operation that failed.
    operation: Box<str>,
    /// Sanitized failure cause.
    cause: AppRequestCause,
    /// Permissions requested for the operation.
    permissions: &'static [Permission],
    /// Whether a mutation may have been applied.
    kind: AppRequestKind,
}

impl AppRequestError {
    /// Build a sanitized request error.
    pub(crate) fn new(
        operation: String,
        cause: AppRequestCause,
        permissions: &'static [Permission],
        kind: AppRequestKind,
    ) -> Self {
        Self {
            operation: operation.into_boxed_str(),
            cause,
            permissions,
            kind,
        }
    }

    /// Convert this error into the command boundary error type.
    pub(crate) fn into_vk(self) -> VkError {
        match self.kind {
            AppRequestKind::MutationUncertain => VkError::AppMutationUncertain(Box::new(self)),
            AppRequestKind::Failed => VkError::AppRequest(Box::new(self)),
        }
    }
}

impl fmt::Display for AppRequestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            AppRequestKind::Failed => write!(
                formatter,
                "GitHub App operation {} failed: {}",
                self.operation, self.cause
            )?,
            AppRequestKind::MutationUncertain => write!(
                formatter,
                "GitHub App mutation {} may have been applied: {}; check the review thread before retrying",
                self.operation, self.cause
            )?,
        }
        write_permissions(formatter, &self.cause, self.permissions)
    }
}

impl std::error::Error for AppRequestError {}

/// Add requested permissions when they explain a refusal or missing resource.
fn write_permissions(
    formatter: &mut fmt::Formatter<'_>,
    cause: &AppRequestCause,
    permissions: &[Permission],
) -> fmt::Result {
    if !permissions.is_empty()
        && matches!(
            cause,
            AppRequestCause::PermissionDenied | AppRequestCause::NotFound
        )
    {
        write!(
            formatter,
            " (requested permissions: {})",
            describe(permissions)
        )?;
    }
    Ok(())
}

/// Map a transport or admission failure to a sanitized cause.
pub(crate) fn cause_from_api_error(error: ApiError) -> AppRequestCause {
    match error {
        ApiError::Http(HttpError::Timeout) => AppRequestCause::Timeout,
        ApiError::Http(HttpError::Transport) => AppRequestCause::Transport,
        ApiError::Http(HttpError::BodyTooLarge) => AppRequestCause::BodyTooLarge,
        ApiError::InvalidRequest => AppRequestCause::InvalidRequest,
        ApiError::Deferred(deferral) => AppRequestCause::Deferred(deferral.reason),
    }
}

/// Whether a failed attempt may succeed when retried.
pub(crate) fn is_transient_api_error(error: &ApiError) -> bool {
    matches!(
        error,
        ApiError::Http(HttpError::Timeout | HttpError::Transport)
    )
}

/// Whether a failed attempt may have applied a mutation.
pub(crate) fn is_uncertain_api_error(error: &ApiError) -> bool {
    matches!(
        error,
        ApiError::Http(HttpError::Timeout | HttpError::Transport | HttpError::BodyTooLarge)
    )
}

/// Map a non-success HTTP status to a sanitized cause.
pub(crate) fn cause_from_status(status: u16) -> AppRequestCause {
    match status {
        401 => AppRequestCause::Unauthorized,
        403 => AppRequestCause::PermissionDenied,
        404 => AppRequestCause::NotFound,
        429 => AppRequestCause::RateLimited,
        500..=599 => AppRequestCause::ServerError(status),
        other => AppRequestCause::HttpStatus(other),
    }
}

/// Whether a non-success HTTP status is a transient server failure.
pub(crate) fn is_transient_status(status: u16) -> bool {
    (500..=599).contains(&status)
}

/// Decode a GraphQL response without retaining its raw body or messages.
pub(crate) fn decode_app_response<T: DeserializeOwned>(body: &str) -> Result<T, AppRequestCause> {
    let value: Value = serde_json::from_str(body).map_err(|_| AppRequestCause::InvalidResponse)?;
    let object = value.as_object().ok_or(AppRequestCause::InvalidResponse)?;
    if let Some(errors) = object
        .get("errors")
        .and_then(Value::as_array)
        .filter(|errors| !errors.is_empty())
    {
        return Err(classify_graphql_errors(errors));
    }
    let data = object
        .get("data")
        .filter(|data| !data.is_null())
        .ok_or(AppRequestCause::EmptyData)?;
    serde_path_to_error::deserialize::<_, T>(data.clone())
        .map_err(|_| AppRequestCause::InvalidResponse)
}

/// Classify GraphQL errors by their type or message semantics only.
fn classify_graphql_errors(errors: &[Value]) -> AppRequestCause {
    errors
        .iter()
        .filter_map(classify_graphql_error)
        .max_by_key(cause_rank)
        .unwrap_or(AppRequestCause::GraphqlErrors(errors.len()))
}

/// Precedence of a classified cause when several errors are present.
const fn cause_rank(cause: &AppRequestCause) -> u8 {
    match cause {
        AppRequestCause::RateLimited => 3,
        AppRequestCause::PermissionDenied => 2,
        AppRequestCause::NotFound => 1,
        _ => 0,
    }
}

/// Lower-cased text of a GraphQL error field.
fn error_field(error: &Value, field: &str) -> String {
    error
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Classify one GraphQL error, preferring its structured type over message
/// text so resource names cannot masquerade as permissions.
fn classify_graphql_error(error: &Value) -> Option<AppRequestCause> {
    let typed = match error_field(error, "type").as_str() {
        "rate_limited" => Some(AppRequestCause::RateLimited),
        "forbidden" => Some(AppRequestCause::PermissionDenied),
        "not_found" => Some(AppRequestCause::NotFound),
        _ => None,
    };
    typed.or_else(|| classify_graphql_message(&error_field(error, "message")))
}

/// A message predicate paired with the cause it identifies.
type MessageCause = (fn(&str) -> bool, AppRequestCause);

/// Message predicates in precedence order, used only when the error type is
/// unrecognized.
const MESSAGE_CAUSES: [MessageCause; 3] = [
    (is_rate_limit_message, AppRequestCause::RateLimited),
    (is_permission_message, AppRequestCause::PermissionDenied),
    (is_not_found_message, AppRequestCause::NotFound),
];

/// Infer a cause from a GraphQL error message when its type is unrecognized.
fn classify_graphql_message(message: &str) -> Option<AppRequestCause> {
    MESSAGE_CAUSES
        .iter()
        .find_map(|(matches, cause)| matches(message).then_some(*cause))
}

/// Whether a message names a rate limit.
fn is_rate_limit_message(message: &str) -> bool {
    message.contains("rate limit")
}

/// Whether a message names a permission or integration-access refusal.
fn is_permission_message(message: &str) -> bool {
    ["not accessible", "permission", "forbidden"]
        .iter()
        .any(|needle| message.contains(needle))
}

/// Whether a message names a missing resource.
fn is_not_found_message(message: &str) -> bool {
    ["not found", "could not resolve"]
        .iter()
        .any(|needle| message.contains(needle))
}

#[cfg(test)]
mod tests {
    //! Tests for sanitized App response classification.

    use serde_json::json;

    use super::{AppRequestCause, decode_app_response};

    #[test]
    fn echoed_token_is_not_retained_in_graphql_error() {
        let body = json!({
            "errors": [{"message": "bad token ghs_echoed_token"}]
        })
        .to_string();

        let cause = decode_app_response::<serde_json::Value>(&body)
            .expect_err("GraphQL errors fail decoding");

        assert_eq!(
            cause,
            AppRequestCause::GraphqlErrors(1),
            "an unclassified error retains only its count"
        );
        assert!(
            !cause.to_string().contains("ghs_echoed_token"),
            "the cause must not quote the echoed credential: {cause}"
        );
    }

    #[test]
    fn graphql_error_causes_are_classified_without_messages() {
        let cases = [
            (
                json!({"errors": [{"type": "RATE_LIMITED"}]}),
                AppRequestCause::RateLimited,
            ),
            (
                json!({"errors": [{"message": "Resource not accessible by integration"}]}),
                AppRequestCause::PermissionDenied,
            ),
            (
                json!({"errors": [{"message": "Could not resolve to a Repository"}]}),
                AppRequestCause::NotFound,
            ),
            (
                json!({
                    "errors": [{
                        "type": "NOT_FOUND",
                        "message": "Could not resolve to a Repository with the name 'owner/permissions'."
                    }]
                }),
                AppRequestCause::NotFound,
            ),
        ];
        for (body, expected) in cases {
            assert_eq!(
                decode_app_response::<serde_json::Value>(&body.to_string())
                    .expect_err("GraphQL errors fail decoding"),
                expected,
                "unexpected classification for {body}"
            );
        }
    }
}

#[cfg(test)]
#[path = "graphql_diagnostics/property_tests.rs"]
mod property_tests;
