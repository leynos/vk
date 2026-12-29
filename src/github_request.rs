//! Share user-agent and API-version constants, REST timeout defaults, and
//! `bearer` and `write_pool` helpers across GitHub adapters.
//! Serve the reply transport, optional resolve REST client and watch API.
//! Let adapters select their origins and TLS connectors, and keep each pool
//! independent so connections never cross adapter boundaries.

use http::{HeaderValue, header::InvalidHeaderValue};

/// Identify the exact client release at every GitHub endpoint.
pub(crate) const USER_AGENT_VALUE: &str = concat!("vk/", env!("CARGO_PKG_VERSION"));
/// Pinned API contract shared by GraphQL and REST.
pub(crate) const API_VERSION: &str = "2022-11-28";
/// Total REST write budget in seconds.
pub(crate) const DEFAULT_HTTP_TIMEOUT_SECS: u64 = 10;
/// Connection budget within the total REST deadline in seconds.
pub(crate) const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 5;

/// Construct a bearer header with debug redaction before returning it.
pub(crate) fn bearer(token: &str) -> Result<HeaderValue, InvalidHeaderValue> {
    let mut value = HeaderValue::from_str(&format!("Bearer {token}"))?;
    value.set_sensitive(true);
    Ok(value)
}

/// Build an independent pool using the adapter's chosen trust roots.
///
/// Both REST adapters share connection limits and cancellation behaviour.
/// Each supplies its connector to preserve its own certificate policy.
pub(crate) fn write_pool<B>(
    https: hyper_rustls::HttpsConnector<hyper_util::client::legacy::connect::HttpConnector>,
    connect_timeout: std::time::Duration,
) -> hyper_util::client::legacy::Client<
    hyper_timeout::TimeoutConnector<
        hyper_rustls::HttpsConnector<hyper_util::client::legacy::connect::HttpConnector>,
    >,
    B,
>
where
    B: hyper::body::Body + Send + Unpin + 'static,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    use hyper_timeout::TimeoutConnector;
    use hyper_util::client::legacy::Client;
    use hyper_util::rt::TokioExecutor;
    let mut connector = TimeoutConnector::new(https);
    connector.set_connect_timeout(Some(connect_timeout));
    Client::builder(TokioExecutor::new())
        .retry_canceled_requests(false)
        .build(connector)
}

#[cfg(test)]
mod tests {
    //! Exercise the header shared by both REST adapters, GraphQL and watch.

    #[test]
    fn bearer_preserves_wire_value_and_redacts_debug_output() {
        let header = super::bearer("fixture-value").expect("valid bearer header");
        assert!(
            header.is_sensitive(),
            "authorization must be sensitive before dispatch"
        );
        assert_eq!(header, "Bearer fixture-value", "preserve the wire value");
        assert!(
            !format!("{header:?}").contains("fixture-value"),
            "debug output must redact the credential"
        );
    }
}
