//! Shared GitHub request conventions. Adapters own origin and credential policy.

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
