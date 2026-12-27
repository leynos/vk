//! Pin the posting origin and trust roots independently of the resolve client.

use super::super::Failure;
use crate::reply::outcome::{FailureClass, WriteState};
use http::{HeaderValue, Method, Request, header};
use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper_rustls::HttpsConnector;
use hyper_timeout::TimeoutConnector;
use hyper_util::client::legacy::{Client, connect::HttpConnector};
use hyper_util::rt::TokioExecutor;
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
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| Failure::authentication("token_file_invalid"))?;
        authorization.set_sensitive(true);
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_webpki_roots()
            .https_or_http()
            .enable_http1()
            .build();
        let mut connector = TimeoutConnector::new(https);
        connector.set_connect_timeout(Some(connect_timeout));
        let client = Client::builder(TokioExecutor::new())
            .retry_canceled_requests(false)
            .build(connector);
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
            .header(
                header::USER_AGENT,
                concat!("vk/", env!("CARGO_PKG_VERSION")),
            )
            .header("x-github-api-version", "2022-11-28");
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
                Failure::unverified("write_outcome_unknown", WriteState::Unknown)
            } else {
                Failure::new(FailureClass::UpstreamUnavailable, "network_error")
            }
        })
    }
}
