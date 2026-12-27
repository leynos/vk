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
use tracing::Instrument;
use url::{Host, Url};

use super::budget::{
    Account, Bucket, Budget, Deferral, Family, RateReport, Reservation, rate_report,
};
use super::http::{HttpError, HttpPort, Opened, StreamPort};
use super::telemetry::{self, RequestRecord};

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
        if is_loopback_http(&url) && is_bare_origin(&url) {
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
    pub(crate) const fn rest(&self) -> u32 {
        self.rest.get()
    }

    /// GraphQL requests so far.
    pub(crate) const fn graphql(&self) -> u32 {
        self.graphql.get()
    }

    /// GraphQL points charged so far.
    pub(crate) const fn graphql_points(&self) -> u32 {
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

/// What one request asks for, apart from who is asking.
struct Call<'a> {
    /// HTTP method.
    method: Method,
    /// Path beneath the origin, beginning with `/`.
    path: &'a str,
    /// JSON body, if the call carries one.
    body: Option<&'a serde_json::Value>,
}

impl<'a> Call<'a> {
    /// A bodiless `GET` of `path`.
    const fn get(path: &'a str) -> Self {
        Self {
            method: Method::GET,
            path,
            body: None,
        }
    }

    /// A `POST` of `body` to `path`.
    const fn post(path: &'a str, body: &'a serde_json::Value) -> Self {
        Self {
            method: Method::POST,
            path,
            body: Some(body),
        }
    }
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

    /// Send a REST `GET` of `path`.
    pub(crate) async fn get(
        &self,
        path: &str,
        credential: &Secret,
    ) -> Result<Response<Bytes>, ApiError> {
        self.rest(&Call::get(path), credential).await
    }

    /// Send a REST `POST` of the JSON `body` to `path`.
    pub(crate) async fn post(
        &self,
        path: &str,
        credential: &Secret,
        body: &serde_json::Value,
    ) -> Result<Response<Bytes>, ApiError> {
        self.rest(&Call::post(path, body), credential).await
    }

    /// Send a REST request.
    async fn rest(
        &self,
        call: &Call<'_>,
        credential: &Secret,
    ) -> Result<Response<Bytes>, ApiError> {
        let request = self.build(call, credential)?;
        self.send(request, credential.account, Family::Rest).await
    }

    /// Send a GraphQL operation.
    pub(crate) async fn graphql(
        &self,
        credential: &Secret,
        body: &serde_json::Value,
    ) -> Result<Response<Bytes>, ApiError> {
        let request = self.build(&Call::post("/graphql", body), credential)?;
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
        let record = RequestRecord::start(family.as_str());
        let span = tracing::debug_span!("watch_request", family = family.as_str());
        let outcome = self.http.send(request).instrument(span).await;
        let (ended, status) = match &outcome {
            Ok(response) => ("response", Some(response.status().as_u16())),
            Err(error) => (error.as_str(), None),
        };
        record.finish(ended, status);
        let report = outcome.as_ref().ok().map(rate_report);
        self.settle(reservation, report.as_ref(), family.as_str());
        Ok(outcome?)
    }

    /// Settle `reservation` with what its response reported, counting a
    /// response of `family` that asked the watch to stay away.
    fn settle(&self, reservation: Reservation, report: Option<&RateReport>, family: &'static str) {
        if report.is_some_and(|observed| observed.pause.is_some()) {
            telemetry::record_rate_limited(family);
        }
        self.budget.settle(reservation, report);
    }

    /// Reserve one request against `bucket` and count it as sent.
    async fn admit(&self, bucket: Bucket) -> Result<Reservation, ApiError> {
        let reservation = self.budget.reserve(bucket).await.map_err(|deferral| {
            telemetry::record_deferral(deferral.reason.as_str());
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
    fn build(&self, call: &Call<'_>, credential: &Secret) -> Result<Request<Bytes>, ApiError> {
        let authorization = credential.bearer().ok_or(ApiError::InvalidRequest)?;
        let payload = call
            .body
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|_| ApiError::InvalidRequest)?;
        let mut builder = Request::builder()
            .method(call.method.clone())
            .uri(self.origin.url(call.path))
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
        let mut request = self.build(&Call::get(path), credential)?;
        request
            .headers_mut()
            .insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        let bucket = Bucket {
            account: credential.account,
            family: Family::Rest,
        };
        let reservation = self.admit(bucket).await?;
        let record = RequestRecord::start("stream");
        let span = tracing::debug_span!("watch_request", family = "stream");
        let outcome = self.http.open(request).instrument(span).await;
        // Only a refusal is a whole response whose headers can be read.
        let (report, ended, status) = match &outcome {
            Ok(Opened::Refused(response)) => {
                let status = Some(response.status().as_u16());
                (Some(rate_report(response)), "response", status)
            }
            Ok(Opened::Stream(_)) => (None, "stream", None),
            Err(error) => (None, error.as_str(), None),
        };
        record.finish(ended, status);
        self.settle(reservation, report.as_ref(), "stream");
        Ok(outcome?)
    }
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
