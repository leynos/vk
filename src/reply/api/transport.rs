//! Pin the posting origin and trust roots independently of the resolve client.

use super::super::Failure;
use http::{HeaderValue, Method, Request, header};
use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper_rustls::HttpsConnector;
use hyper_timeout::TimeoutConnector;
use hyper_util::client::legacy::{Client, connect::HttpConnector};

use std::time::Duration;

/// A dedicated connection pool. Hyper never follows redirects and this
/// builder disables its automatic retry on a stale pooled connection.
pub(super) struct Transport {
    /// The only origin trusted to receive the credential.
    origin: String,
    /// Redacted even in a formatted request.
    authorization: HeaderValue,
    /// The same stack as watch, with a separate connection deadline.
    client: Client<TimeoutConnector<HttpsConnector<HttpConnector>>, Full<Bytes>>,
}

impl Transport {
    /// Use the normalized origin and single token from the checked host file.
    pub(super) fn new(
        token: &str,
        origin: &str,
        connect_timeout: Duration,
    ) -> Result<Self, Failure> {
        let authorization = crate::github_request::bearer(token)
            .map_err(|_| Failure::authentication("token_file_invalid"))?;

        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_webpki_roots()
            .https_or_http()
            .enable_http1()
            .build();
        let client = crate::github_request::write_pool(https, connect_timeout);
        Ok(Self {
            origin: origin.to_owned(),
            authorization,
            client,
        })
    }

    /// Accept only relative routes constructed by the reply adapter.
    pub(super) fn request(
        &self,
        route: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Request<Full<Bytes>>, Failure> {
        let mut builder = Request::builder()
            .uri(format!("{}{route}", self.origin))
            .header(header::AUTHORIZATION, &self.authorization)
            .header(header::ACCEPT, "application/vnd.github+json")
            .header(header::USER_AGENT, crate::github_request::USER_AGENT_VALUE)
            .header("x-github-api-version", crate::github_request::API_VERSION);
        if body.is_some() {
            builder = builder
                .method(Method::POST)
                .header(header::CONTENT_TYPE, "application/json");
        }
        builder
            .body(Full::new(Bytes::from(body.unwrap_or_default())))
            .map_err(|_| Failure::usage("invalid_api_origin"))
    }

    /// Return immediately after headers so an interrupted body cannot hide a refusal.
    pub(super) async fn send(
        &self,
        request: Request<Full<Bytes>>,
    ) -> Result<http::Response<Incoming>, Failure> {
        let write = request.method() == Method::POST;
        self.client.request(request).await.map_err(|error| {
            if write && !error.is_connect() {
                Failure::unverified("write_outcome_unknown", "unknown")
            } else {
                Failure::new("upstream_unavailable", "network_error")
            }
        })
    }
}
