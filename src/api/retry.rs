//! Retry configuration and policy helpers for GraphQL requests.

use crate::VkError;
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

/// Determines whether a `VkError` is transient and should be retried.
/// Returns `true` for typed connection, timeout, and body-read failures,
/// HTTP 5xx, empty responses (`VkError::EmptyResponse`), and for
/// `VkError::BadResponseSerde` errors only when
/// `is_transient_serde_error(status, snippet)` returns true (indicating
/// transient HTML-looking responses). All other `VkError` variants return
/// `false`.
///
/// # Examples
/// ```ignore
/// use vk::VkError;
/// use vk::api::retry::should_retry;
///
/// let err = VkError::RequestContext {
///     context: "ctx".into(),
///     source: Box::new(std::io::Error::other("boom")),
/// };
/// assert!(!should_retry(&err));
/// ```
pub fn should_retry(err: &VkError) -> bool {
    match err {
        VkError::RequestContext { source, .. } => matches!(
            source.downcast_ref::<crate::api::client::TransportFailure>(),
            Some(
                crate::api::client::TransportFailure::Send(_)
                    | crate::api::client::TransportFailure::Timeout(_)
                    | crate::api::client::TransportFailure::Body(
                        crate::bounded_http::BodyError::Read(_)
                    )
            )
        ),
        VkError::HttpStatus(status, _) => (500..600).contains(status),
        VkError::EmptyResponse { .. } => true,
        VkError::BadResponseSerde {
            status, snippet, ..
        } => is_transient_serde_error(*status, snippet),
        _ => false,
    }
}

/// Determine whether a deserialization error looks transient.
///
/// Standard HTML responses and 5xx/429 responses are retryable.
fn is_transient_serde_error(status: u16, snippet: &str) -> bool {
    match status {
        429 | 500..=599 => true,
        600.. => false,
        _ => snippet.trim_start().starts_with('<'),
    }
}

#[cfg(test)]
mod tests {
    //! Tests for the retry policy.

    use super::{is_transient_serde_error, should_retry};
    use crate::VkError;
    use crate::api::client::TransportFailure;
    use crate::bounded_http::BodyError;
    use crate::github_rate_limit::{LimitKind, RateLimit, RateLimitError};
    use rstest::rstest;
    use std::time::SystemTime;

    #[rstest]
    #[case(
        VkError::RequestContext {
            context: "ctx".into(),
            source: Box::new(std::io::Error::other("boom")),
        },
        false
    )]
    #[case(
        VkError::EmptyResponse {
            status: 500,
            operation: "op".into(),
            snippet: "body".into(),
        },
        true
    )]
    #[case(
        VkError::BadResponseSerde {
            status: 429,
            message: "bad".into(),
            snippet: "<html>oops</html>".into(),
        },
        true
    )]
    #[case(
        VkError::BadResponseSerde {
            status: 400,
            message: "bad".into(),
            snippet: "{\"error\":\"nope\"}".into(),
        },
        false
    )]
    #[case(VkError::ApiErrors("boom".into()), false)]
    #[case(VkError::HttpStatus(401, "authentication failed".into()), false)]
    #[case(VkError::HttpStatus(500, "server failed".into()), true)]
    #[case(
        VkError::RequestContext {
            context: "ctx".into(),
            source: Box::new(TransportFailure::Timeout(std::time::Duration::from_secs(1))),
        },
        true
    )]
    #[case(
        VkError::RequestContext {
            context: "ctx".into(),
            source: Box::new(TransportFailure::Send(Box::new(
                std::io::Error::other("disconnected")
            ))),
        },
        true
    )]
    #[case(
        VkError::RequestContext {
            context: "ctx".into(),
            source: Box::new(TransportFailure::Body(BodyError::TooLarge)),
        },
        false
    )]
    #[case(
        VkError::RequestContext {
            context: "ctx".into(),
            source: Box::new(TransportFailure::Body(BodyError::Read(Box::new(
                std::io::Error::other("broken body")
            )))),
        },
        true
    )]
    fn should_retry_cases(#[case] err: VkError, #[case] expected: bool) {
        assert_eq!(should_retry(&err), expected);
    }

    #[test]
    fn a_typed_rate_limit_stops_the_generic_retry_loop() {
        let error = VkError::RequestContext {
            context: "GraphQL rate limit".into(),
            source: Box::new(RateLimitError::new(
                429,
                RateLimit {
                    kind: LimitKind::Secondary,
                    wait: None,
                },
                SystemTime::UNIX_EPOCH,
            )),
        };
        assert!(
            !should_retry(&error),
            "rate limits need the server's wait policy"
        );
    }

    #[rstest]
    #[case(500, "{}", true)]
    #[case(599, "{}", true)]
    #[case(600, "{}", false)]
    #[case(600, "<html>", false)]
    #[case(429, "{}", true)]
    #[case(400, "<html>", true)]
    #[case(400, "{\"error\":\"nope\"}", false)]
    fn is_transient_serde_error_cases(
        #[case] status: u16,
        #[case] snippet: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(is_transient_serde_error(status, snippet), expected);
    }
}
