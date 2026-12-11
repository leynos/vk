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

use super::budget::{Account, Bucket, Budget, Deferral, Family, Reservation, rate_report};
use super::http::{HttpError, HttpPort, Opened, StreamPort};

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
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.0)
    }
}

/// A bearer credential that never appears in `Debug` output.
///
/// It knows whose rate-limit allowance it draws on, so a request cannot be
/// charged to the wrong one.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Secret {
    /// The credential.
    value: String,
    /// Whose allowance requests made with it are charged to.
    account: Account,
}

impl Secret {
    /// Wrap a JWT that authenticates as the App itself.
    pub(crate) const fn app_jwt(value: String) -> Self {
        Self {
            value,
            account: Account::App,
        }
    }

    /// Wrap a token issued to `installation_id`.
    pub(crate) const fn installation_token(value: String, installation_id: u64) -> Self {
        Self {
            value,
            account: Account::Installation(installation_id),
        }
    }

    /// Build the `Authorization` header value, marked sensitive.
    fn bearer(&self) -> Option<HeaderValue> {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", self.value)).ok()?;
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
    /// The shared budget did not admit the request; nothing was sent.
    #[error("request deferred ({})", .0.reason.as_str())]
    Deferred(Deferral),
}

/// Sends authenticated requests to the validated origin, admitting each
/// against the shared budget and counting those that are sent.
pub(crate) struct ApiClient<'a, H> {
    /// Transport.
    http: &'a H,
    /// Validated origin every request targets.
    origin: &'a ApiOrigin,
    /// Per-invocation request counters.
    counts: &'a RequestCounts,
    /// Allowance shared with other processes on this host.
    budget: &'a dyn Budget,
}

impl<'a, H: HttpPort> ApiClient<'a, H> {
    /// Bind a transport to an origin, counters, and the shared budget.
    pub(crate) const fn new(
        http: &'a H,
        origin: &'a ApiOrigin,
        counts: &'a RequestCounts,
        budget: &'a dyn Budget,
    ) -> Self {
        Self {
            http,
            origin,
            counts,
            budget,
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
        let request = self.build(method, path, credential, body)?;
        self.send(request, credential.account, Family::Rest).await
    }

    /// Send a GraphQL operation.
    pub(crate) async fn graphql(
        &self,
        credential: &Secret,
        body: &serde_json::Value,
    ) -> Result<Response<Bytes>, ApiError> {
        let request = self.build(Method::POST, "/graphql", credential, Some(body))?;
        self.send(request, credential.account, Family::Graphql)
            .await
    }

    /// Send `request` if the budget admits it, and report how it ended.
    ///
    /// A request that is not admitted is neither sent nor counted.
    async fn send(
        &self,
        request: Request<Bytes>,
        account: Account,
        family: Family,
    ) -> Result<Response<Bytes>, ApiError> {
        let reservation = self.admit(Bucket { account, family }).await?;
        let outcome = self.http.send(request).await;
        let report = outcome.as_ref().ok().map(rate_report);
        self.budget.settle(reservation, report.as_ref());
        Ok(outcome?)
    }

    /// Reserve one request against `bucket` and count it as sent.
    async fn admit(&self, bucket: Bucket) -> Result<Reservation, ApiError> {
        let reservation = self.budget.reserve(bucket).await.map_err(|deferral| {
            tracing::debug!(
                reason = deferral.reason.as_str(),
                until = ?deferral.until,
                "request deferred by the shared budget"
            );
            ApiError::Deferred(deferral)
        })?;
        let counter = match bucket.family {
            Family::Rest => &self.counts.rest,
            Family::Graphql => &self.counts.graphql,
        };
        counter.set(counter.get().saturating_add(1));
        Ok(reservation)
    }

    /// Build one authenticated request to the validated origin.
    fn build(
        &self,
        method: Method,
        path: &str,
        credential: &Secret,
        body: Option<&serde_json::Value>,
    ) -> Result<Request<Bytes>, ApiError> {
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
        builder
            .body(Bytes::from(payload.unwrap_or_default()))
            .map_err(|_| ApiError::InvalidRequest)
    }
}

impl<H: HttpPort + StreamPort> ApiClient<'_, H> {
    /// Ask for the event stream at `path`.
    ///
    /// Opening a stream is one REST request: it is admitted and counted
    /// like any other. The events that follow cost nothing.
    pub(crate) async fn open_stream(
        &self,
        path: &str,
        credential: &Secret,
    ) -> Result<Opened<H::Body>, ApiError> {
        let mut request = self.build(Method::GET, path, credential, None)?;
        request
            .headers_mut()
            .insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        let bucket = Bucket {
            account: credential.account,
            family: Family::Rest,
        };
        let reservation = self.admit(bucket).await?;
        let outcome = self.http.open(request).await;
        // Only a refusal is a whole response whose headers can be read.
        let report = match &outcome {
            Ok(Opened::Refused(response)) => Some(rate_report(response)),
            Ok(Opened::Stream(_)) | Err(_) => None,
        };
        self.budget.settle(reservation, report.as_ref());
        Ok(outcome?)
    }
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
