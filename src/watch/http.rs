//! The HTTP port for watch traffic.
//!
//! Watch needs response headers (rate-limit and retry information) and owns
//! its own retries, so it cannot use the GraphQL client's header-free,
//! retrying transport. [`HttpPort`] is the single seam every watch request
//! crosses — authentication included — which gives request accounting one
//! place to stand and lets tests substitute a scripted transport.
//! [`StreamPort`] is the same seam for the one long-lived response, the
//! event stream, whose body is read as it arrives instead of collected.

use std::time::Duration;

use http::{Request, Response};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use thiserror::Error;

/// Largest response body collected for one short request (one MiB).
pub(crate) const MAX_RESPONSE_BODY_BYTES: usize = 1024 * 1024;
/// Deadline for one short request, covering connection and body.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Why a request produced no response.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HttpError {
    /// The request did not complete within its deadline.
    #[error("request timed out")]
    Timeout,
    /// The connection failed or was interrupted.
    #[error("transport failure")]
    Transport,
    /// The response body exceeded the collection bound.
    #[error("response body too large")]
    BodyTooLarge,
}

impl HttpError {
    /// Stable name used as a metric label.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Transport => "transport",
            Self::BodyTooLarge => "body_too_large",
        }
    }
}

/// Sends one bounded request and collects its response.
pub(crate) trait HttpPort {
    /// Send `request`, returning the status, headers, and whole body.
    async fn send(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError>;
}

/// A response body read as it arrives.
pub(crate) trait Chunks {
    /// The next piece of the body, or `None` when the server ended it.
    async fn chunk(&mut self) -> Result<Option<Bytes>, HttpError>;
}

/// How a request for a stream was answered.
pub(crate) enum Opened<B> {
    /// The server is streaming events.
    Stream(Response<Bytes>, B),
    /// The server answered with an ordinary, collected response instead.
    Collected(Response<Bytes>),
}

/// Opens one long-lived response.
pub(crate) trait StreamPort {
    /// Body of an opened stream.
    type Body: Chunks;

    /// Send `request` and return once the response head has arrived.
    ///
    /// Only a successful `text/event-stream` response is left streaming;
    /// anything else is collected under the bounds of a short request.
    async fn open(&self, request: Request<Bytes>) -> Result<Opened<Self::Body>, HttpError>;
}

/// Production transport: a pooled Hyper client over rustls.
pub(crate) struct HyperHttp {
    /// Pooled client shared by every watch request.
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
}

impl HyperHttp {
    /// Build the transport with Mozilla's bundled roots.
    ///
    /// Plain `http://` is accepted by the connector because loopback test
    /// servers use it; the API origin is validated before any request is
    /// built, so production traffic is always `https://`.
    pub(crate) fn new() -> Self {
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_webpki_roots()
            .https_or_http()
            .enable_http1()
            .build();
        Self {
            client: Client::builder(TokioExecutor::new()).build(connector),
        }
    }

    /// Send the request and collect a bounded body, without a deadline.
    async fn exchange(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        collect(self.head(request).await?).await
    }

    /// Send the request and return when the response head arrives.
    async fn head(&self, request: Request<Bytes>) -> Result<Response<Incoming>, HttpError> {
        self.client
            .request(request.map(Full::new))
            .await
            .map_err(|_| HttpError::Transport)
    }
}

/// Collect a response body, up to the bound for a short request.
async fn collect(response: Response<Incoming>) -> Result<Response<Bytes>, HttpError> {
    let (parts, body) = response.into_parts();
    let collected = Limited::new(body, MAX_RESPONSE_BODY_BYTES)
        .collect()
        .await
        .map_err(|error| {
            if error.is::<http_body_util::LengthLimitError>() {
                HttpError::BodyTooLarge
            } else {
                HttpError::Transport
            }
        })?;
    Ok(Response::from_parts(parts, collected.to_bytes()))
}

/// Whether `response` is the start of an event stream.
fn is_event_stream(response: &Response<Incoming>) -> bool {
    let is_declared = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim_start().starts_with("text/event-stream"));
    response.status().is_success() && is_declared
}

/// The body of an event stream served by Hyper.
pub(crate) struct HyperChunks(Incoming);

impl Chunks for HyperChunks {
    async fn chunk(&mut self) -> Result<Option<Bytes>, HttpError> {
        loop {
            match self.0.frame().await {
                None => return Ok(None),
                Some(Err(_)) => return Err(HttpError::Transport),
                Some(Ok(frame)) => {
                    // Trailers carry nothing a watch reads.
                    if let Ok(data) = frame.into_data() {
                        return Ok(Some(data));
                    }
                }
            }
        }
    }
}

impl StreamPort for HyperHttp {
    type Body = HyperChunks;

    async fn open(&self, request: Request<Bytes>) -> Result<Opened<HyperChunks>, HttpError> {
        // The deadline covers the head, and the body of a refusal. A stream
        // has no deadline of its own: its reader watches for silence.
        let opening = async {
            let response = self.head(request).await?;
            if is_event_stream(&response) {
                let (head, body) = response.into_parts();
                return Ok(Opened::Stream(
                    Response::from_parts(head, Bytes::new()),
                    HyperChunks(body),
                ));
            }
            collect(response).await.map(Opened::Collected)
        };
        tokio::time::timeout(REQUEST_TIMEOUT, opening)
            .await
            .map_err(|_| HttpError::Timeout)?
    }
}

impl HttpPort for HyperHttp {
    async fn send(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        tokio::time::timeout(REQUEST_TIMEOUT, self.exchange(request))
            .await
            .map_err(|_| HttpError::Timeout)?
    }
}

#[cfg(test)]
#[path = "http_fake.rs"]
pub(crate) mod fake;

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
