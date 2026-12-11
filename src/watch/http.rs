//! The HTTP port for watch traffic.
//!
//! Watch needs response headers (rate-limit and retry information) and owns
//! its own retries, so it cannot use the GraphQL client's header-free,
//! retrying transport. [`HttpPort`] is the single seam every watch request
//! crosses — authentication included — which gives request accounting one
//! place to stand and lets tests substitute a scripted transport.

use std::time::Duration;

use http::{Request, Response};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use thiserror::Error;

/// Largest response body collected for one short request (one MiB).
const MAX_RESPONSE_BODY_BYTES: usize = 1024 * 1024;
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

/// Sends one bounded request and collects its response.
pub(crate) trait HttpPort {
    /// Send `request`, returning the status, headers, and whole body.
    async fn send(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError>;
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
        let response = self
            .client
            .request(request.map(Full::new))
            .await
            .map_err(|_| HttpError::Transport)?;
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
}

impl HttpPort for HyperHttp {
    async fn send(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        tokio::time::timeout(REQUEST_TIMEOUT, self.exchange(request))
            .await
            .map_err(|_| HttpError::Timeout)?
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! A scripted transport that records what was sent.

    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::future::Future;

    use futures::future::lazy;

    use http::{Request, Response, StatusCode};
    use hyper::body::Bytes;

    use super::{HttpError, HttpPort};

    /// What one recorded request looked like.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct Sent {
        /// Request method.
        pub(crate) method: String,
        /// Absolute request URL.
        pub(crate) url: String,
        /// `Authorization` header value.
        pub(crate) authorization: String,
        /// Request body, parsed as JSON; null when empty.
        pub(crate) body: serde_json::Value,
    }

    /// Replies in order and fails once the script is exhausted.
    #[derive(Default)]
    pub(crate) struct FakeHttp {
        /// Replies not yet given.
        replies: RefCell<VecDeque<Result<Response<Bytes>, HttpError>>>,
        /// Requests received so far.
        sent: RefCell<Vec<Sent>>,
    }

    impl FakeHttp {
        /// Queue a JSON reply.
        pub(crate) fn reply(&self, status: u16, body: &serde_json::Value) -> &Self {
            self.reply_with(status, &[], body)
        }

        /// Queue a JSON reply with extra headers.
        pub(crate) fn reply_with(
            &self,
            status: u16,
            headers: &[(&str, &str)],
            body: &serde_json::Value,
        ) -> &Self {
            let mut builder =
                Response::builder().status(StatusCode::from_u16(status).expect("valid status"));
            for (name, value) in headers {
                builder = builder.header(*name, *value);
            }
            let response = builder
                .body(Bytes::from(body.to_string()))
                .expect("scripted response is well formed");
            self.replies.borrow_mut().push_back(Ok(response));
            self
        }

        /// Queue a transport failure.
        pub(crate) fn fail(&self, error: HttpError) -> &Self {
            self.replies.borrow_mut().push_back(Err(error));
            self
        }

        /// Requests received so far.
        pub(crate) fn sent(&self) -> Vec<Sent> {
            self.sent.borrow().clone()
        }
    }

    impl HttpPort for FakeHttp {
        fn send(
            &self,
            request: Request<Bytes>,
        ) -> impl Future<Output = Result<Response<Bytes>, HttpError>> {
            // Deferred to the first poll, as a real transport would be.
            lazy(move |_| {
                let authorization = request
                    .headers()
                    .get(http::header::AUTHORIZATION)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                self.sent.borrow_mut().push(Sent {
                    method: request.method().to_string(),
                    url: request.uri().to_string(),
                    authorization,
                    body: serde_json::from_slice(request.body()).unwrap_or(serde_json::Value::Null),
                });
                self.replies
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or(Err(HttpError::Transport))
            })
        }
    }
}
