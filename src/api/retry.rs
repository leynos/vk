//! Retry configuration and policy helpers for GraphQL requests.

use super::{EnvelopeKind, GraphQlError};
use backon::ExponentialBuilder;
use tokio::time::Duration;

/// Configuration for retrying failed GraphQL requests.
#[derive(Clone, Copy, Debug)]
pub struct RetryConfig {
    /// Number of retries permitted after the initial request.
    pub attempts: usize,
    /// Base delay for the exponential backoff.
    pub base_delay: Duration,
    /// Request timeout applied to each HTTP call.
    pub request_timeout: Duration,
    /// Whether to jitter the backoff delay.
    pub jitter: bool,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            attempts: 5,
            base_delay: Duration::from_millis(200),
            request_timeout: Duration::from_secs(30),
            jitter: true,
        }
    }
}

/// Build an exponential backoff retry builder from the given configuration.
///
/// The builder uses the configured attempt count and base delay, and applies
/// jitter when enabled.
/// The `request_timeout` field is handled by the HTTP client and is not used
/// to configure the backoff policy.
///
/// # Examples
/// ```ignore
/// use vk::api::RetryConfig;
/// use vk::api::retry::build_retry_builder;
///
/// let config = RetryConfig {
///     attempts: 3,
///     ..RetryConfig::default()
/// };
/// let _builder = build_retry_builder(config);
/// ```
pub fn build_retry_builder(config: RetryConfig) -> ExponentialBuilder {
    let builder = ExponentialBuilder::default()
        .with_min_delay(config.base_delay)
        .with_max_times(config.attempts);
    if config.jitter {
        builder.with_jitter()
    } else {
        builder
    }
}

/// Determine whether a typed GraphQL failure is safe to retry for a read.
///
/// # Examples
/// ```ignore
/// use vk::api::GraphQlError;
/// use vk::api::retry::should_retry;
/// let error = GraphQlError::BodyLimit { context: "query".into() };
/// assert!(!should_retry(&error));
/// ```
pub fn should_retry(err: &GraphQlError) -> bool {
    match err {
        GraphQlError::Transport { .. }
        | GraphQlError::Timeout { .. }
        | GraphQlError::BodyRead { .. }
        | GraphQlError::ServerRetryAfter { .. }
        | GraphQlError::MissingData { .. } => true,
        GraphQlError::HttpStatus { status, .. } => (500..600).contains(status),
        GraphQlError::MalformedEnvelope { status, kind, .. } => {
            (500..600).contains(status)
                || *status == 429
                || (*status < 600 && *kind == EnvelopeKind::Html)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    //! Typed retry-policy cases at the GraphQL core boundary.

    use super::should_retry;
    use crate::api::{EnvelopeKind, GraphQlError, PaginationError};
    use rstest::rstest;

    #[rstest]
    #[case(GraphQlError::Transport { context: "op".into(), source: Box::new(std::io::Error::other("disconnected")) }, true)]
    #[case(GraphQlError::Timeout { context: "op".into(), duration: std::time::Duration::from_secs(1) }, true)]
    #[case(GraphQlError::BodyRead { context: "op".into(), source: Box::new(std::io::Error::other("broken body")) }, true)]
    #[case(GraphQlError::BodyLimit { context: "op".into() }, false)]
    #[case(GraphQlError::ServerRetryAfter { context: "op".into(), status: 503, retry_after: std::time::Duration::from_secs(1), details: None }, true)]
    #[case(GraphQlError::RequestBuild { context: "op".into(), source: Box::new(std::io::Error::other("bad URI")) }, false)]
    #[case(GraphQlError::HttpStatus { status: 401, message: "authentication failed".into(), details: None }, false)]
    #[case(GraphQlError::HttpStatus { status: 500, message: "server failed".into(), details: None }, true)]
    #[case(GraphQlError::HttpStatus { status: 599, message: "server failed".into(), details: None }, true)]
    #[case(GraphQlError::HttpStatus { status: 600, message: "extension status".into(), details: None }, false)]
    #[case(GraphQlError::MissingData { status: 200, operation: "op".into(), snippet: "{}".into() }, true)]
    #[case(GraphQlError::MalformedEnvelope { status: 400, message: "bad".into(), snippet: "{}".into(), kind: EnvelopeKind::Other }, false)]
    #[case(GraphQlError::MalformedEnvelope { status: 400, message: "bad".into(), snippet: "<html>".into(), kind: EnvelopeKind::Html }, true)]
    #[case(GraphQlError::MalformedEnvelope { status: 600, message: "bad".into(), snippet: "<html>".into(), kind: EnvelopeKind::Html }, false)]
    #[case(GraphQlError::Pagination(PaginationError::RepeatedCursor), false)]
    fn should_retry_cases(#[case] error: GraphQlError, #[case] expected: bool) {
        assert_eq!(
            should_retry(&error),
            expected,
            "retry classification must use the typed case"
        );
    }
}
