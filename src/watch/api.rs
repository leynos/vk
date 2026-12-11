//! Build authenticated requests against the validated API origin.
//!
//! Credentials are attached only to URLs this module constructs from the
//! trusted origin and a path made of verified identifiers. A URL taken from a
//! response or an event is never given a credential.

use std::cell::Cell;

use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use http::{HeaderValue, Method, Request, Response};
use hyper::body::Bytes;
use thiserror::Error;
use url::{Host, Url};

use super::http::{HttpError, HttpPort};

/// The production API origin.
const GITHUB_API_ORIGIN: &str = "https://api.github.com";
/// REST API version requested on every call.
const API_VERSION: &str = "2022-11-28";
/// User agent sent on every call.
const USER_AGENT_VALUE: &str = concat!("vk/", env!("CARGO_PKG_VERSION"));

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
    /// accepted: watch must not send an installation token anywhere else.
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
        let is_loopback = match url.host() {
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Ipv6(address)) => address.is_loopback(),
            Some(Host::Domain(_)) | None => false,
        };
        let is_bare_origin = url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none();
        let is_loopback_http = url.scheme() == "http" && is_loopback;
        if is_loopback_http && is_bare_origin {
            Ok(Self(trimmed.to_owned()))
        } else {
            Err(OriginError)
        }
    }

    /// Absolute URL for `path`, which must begin with `/`.
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.0)
    }
}

/// A bearer credential that never appears in `Debug` output.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Secret(String);

impl Secret {
    /// Wrap a credential.
    pub(crate) const fn new(value: String) -> Self {
        Self(value)
    }

    /// Build the `Authorization` header value, marked sensitive.
    fn bearer(&self) -> Option<HeaderValue> {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", self.0)).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(<redacted>)")
    }
}

/// Requests issued by one invocation, by API family.
#[derive(Debug, Default)]
pub(crate) struct RequestCounts {
    /// REST requests, including authentication.
    rest: Cell<u32>,
    /// GraphQL requests.
    graphql: Cell<u32>,
    /// GraphQL points GitHub reported charging.
    graphql_points: Cell<u32>,
}

impl RequestCounts {
    /// REST requests so far.
    pub(crate) fn rest(&self) -> u32 {
        self.rest.get()
    }

    /// GraphQL requests so far.
    pub(crate) fn graphql(&self) -> u32 {
        self.graphql.get()
    }

    /// GraphQL points charged so far.
    pub(crate) fn graphql_points(&self) -> u32 {
        self.graphql_points.get()
    }

    /// Record the point cost GitHub reported for one GraphQL request.
    pub(crate) fn charge_graphql_points(&self, points: u32) {
        self.graphql_points
            .set(self.graphql_points.get().saturating_add(points));
    }
}

/// Why a request could not be sent or answered.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiError {
    /// The transport failed.
    #[error(transparent)]
    Http(#[from] HttpError),
    /// The request could not be built, for example from a malformed token.
    #[error("request could not be built")]
    InvalidRequest,
}

/// Sends authenticated requests to the validated origin and counts them.
pub(crate) struct ApiClient<'a, H> {
    /// Transport.
    http: &'a H,
    /// Validated origin every request targets.
    origin: &'a ApiOrigin,
    /// Per-invocation request counters.
    counts: &'a RequestCounts,
}

impl<'a, H: HttpPort> ApiClient<'a, H> {
    /// Bind a transport to an origin and counters.
    pub(crate) const fn new(http: &'a H, origin: &'a ApiOrigin, counts: &'a RequestCounts) -> Self {
        Self {
            http,
            origin,
            counts,
        }
    }

    /// Send a REST request to `path` with an optional JSON body.
    pub(crate) async fn rest(
        &self,
        method: Method,
        path: &str,
        credential: &Secret,
        body: Option<&serde_json::Value>,
    ) -> Result<Response<Bytes>, ApiError> {
        self.counts
            .rest
            .set(self.counts.rest.get().saturating_add(1));
        self.send(method, path, credential, body).await
    }

    /// Send a GraphQL operation.
    pub(crate) async fn graphql(
        &self,
        credential: &Secret,
        body: &serde_json::Value,
    ) -> Result<Response<Bytes>, ApiError> {
        self.counts
            .graphql
            .set(self.counts.graphql.get().saturating_add(1));
        self.send(Method::POST, "/graphql", credential, Some(body))
            .await
    }

    /// Build and send one request.
    async fn send(
        &self,
        method: Method,
        path: &str,
        credential: &Secret,
        body: Option<&serde_json::Value>,
    ) -> Result<Response<Bytes>, ApiError> {
        let authorization = credential.bearer().ok_or(ApiError::InvalidRequest)?;
        let payload = body
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|_| ApiError::InvalidRequest)?;
        let mut builder = Request::builder()
            .method(method)
            .uri(self.origin.url(path))
            .header(AUTHORIZATION, authorization)
            .header(ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", API_VERSION)
            .header(USER_AGENT, USER_AGENT_VALUE);
        if payload.is_some() {
            builder = builder.header(CONTENT_TYPE, "application/json");
        }
        let request = builder
            .body(Bytes::from(payload.unwrap_or_default()))
            .map_err(|_| ApiError::InvalidRequest)?;
        Ok(self.http.send(request).await?)
    }
}

#[cfg(test)]
mod tests {
    //! Tests for origin validation and credential redaction.

    use super::{ApiOrigin, OriginError, Secret};
    use rstest::rstest;

    #[rstest]
    #[case::github("https://api.github.com")]
    #[case::github_trailing_slash("https://api.github.com/")]
    #[case::loopback_v4("http://127.0.0.1:8080")]
    #[case::loopback_v6("http://[::1]:8080")]
    fn accepts_trusted_origins(#[case] text: &str) {
        assert!(
            ApiOrigin::parse(text).is_ok(),
            "{text} should be an accepted origin"
        );
    }

    #[rstest]
    #[case::other_host("https://example.com")]
    #[case::plain_github("http://api.github.com")]
    #[case::lookalike("https://api.github.com.example.com")]
    #[case::loopback_name("http://localhost:8080")]
    #[case::loopback_https_path("http://127.0.0.1:8080/api")]
    #[case::private_network("http://192.168.1.10:8080")]
    #[case::credentials("http://user:pw@127.0.0.1:8080")]
    #[case::not_a_url("api.github.com")]
    fn rejects_untrusted_origins(#[case] text: &str) {
        assert_eq!(
            ApiOrigin::parse(text),
            Err(OriginError),
            "{text} must not receive an installation token"
        );
    }

    #[test]
    fn secrets_are_redacted_in_debug_output() {
        let secret = Secret::new("ghs_example".to_owned());
        assert_eq!(
            format!("{secret:?}"),
            "Secret(<redacted>)",
            "a credential must never be printed"
        );
    }
}
