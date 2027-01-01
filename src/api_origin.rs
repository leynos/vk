//! Trusted network destinations for authenticated reply and watch requests.

use thiserror::Error;
use url::{Host, Url};

/// The production API origin.
const GITHUB_API_ORIGIN: &str = "https://api.github.com";

/// Why an API origin was rejected.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
#[error("api_origin must be https://api.github.com, or an http:// loopback address for tests")]
pub(crate) struct OriginError;

/// A validated API origin without a trailing slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiOrigin(String);

impl ApiOrigin {
    /// The GitHub.com API origin.
    pub(crate) fn github() -> Self {
        Self(GITHUB_API_ORIGIN.to_owned())
    }

    /// Validate an origin from trusted host configuration.
    ///
    /// Only the GitHub.com API, or plain HTTP on a loopback address, is
    /// accepted: clients must not send a token anywhere else.
    ///
    /// # Errors
    ///
    /// Returns [`OriginError`] for any other origin.
    pub(crate) fn parse(text: &str) -> Result<Self, OriginError> {
        let trimmed = text.trim_end_matches('/');
        if trimmed == GITHUB_API_ORIGIN {
            return Ok(Self::github());
        }
        let url = Url::parse(trimmed).map_err(|_| OriginError)?;
        if is_loopback_http(&url) && is_bare_origin(&url) {
            Ok(Self(url.origin().ascii_serialization()))
        } else {
            Err(OriginError)
        }
    }

    /// Transfer the validated origin to the reply HTTP adapter.
    pub(crate) fn into_string(self) -> String {
        self.0
    }

    /// The host, and port if any, that requests are sent to.
    ///
    /// Rate-limit allowances belong to an API host, so this names the host
    /// in the shared ledger.
    pub(crate) fn authority(&self) -> &str {
        self.0
            .split_once("://")
            .map_or(self.0.as_str(), |(_, authority)| authority)
    }

    /// Absolute URL for `path`, which must begin with `/`.
    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.0)
    }
}

/// Whether `url` is plain HTTP to a loopback address.
fn is_loopback_http(url: &Url) -> bool {
    let is_loopback = match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        Some(Host::Domain(_)) | None => false,
    };
    url.scheme() == "http" && is_loopback
}

/// Whether `url` is only a scheme and authority, with nothing a request
/// could be redirected or credentialled through.
fn is_bare_origin(url: &Url) -> bool {
    url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

#[cfg(test)]
mod property_tests;

#[cfg(test)]
mod tests {
    //! Normalized origins must drive every authenticated adapter consistently.

    use super::ApiOrigin;
    use rstest::rstest;

    #[rstest]
    #[case::space("http://127.0.0.1:8080 ", "127.0.0.1:8080")]
    #[case::default_port("http://127.0.0.1:80/", "127.0.0.1")]
    #[case::ipv6("http://[0:0:0:0:0:0:0:1]:8080/", "[::1]:8080")]
    fn normalized_origins_drive_requests_and_budget_keys(
        #[case] text: &str,
        #[case] authority: &str,
    ) {
        let origin = ApiOrigin::parse(text).expect("trusted loopback origin");
        let expected = format!("http://{authority}");
        assert_eq!(
            origin.authority(),
            authority,
            "budget key must use the normalized authority"
        );
        assert_eq!(
            origin.url("/graphql"),
            format!("{expected}/graphql"),
            "requests must use the normalized origin"
        );
        assert_eq!(
            origin.into_string(),
            expected,
            "reply adapter must receive the normalized origin"
        );
    }
}
