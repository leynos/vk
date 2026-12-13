//! The HTTP port for watch traffic.
//!
//! Watch needs response headers (rate-limit and retry information) and owns
//! its own retries, so it cannot use the GraphQL client's header-free,
//! retrying transport. [`HttpPort`] is the single seam every watch request
//! crosses — authentication included — which gives request accounting one
//! place to stand and lets tests substitute a scripted transport.
//! [`StreamPort`] is the same seam for the one long-lived response, the
//! event stream, whose body is read as it arrives instead of collected.

use std::time::{Duration, Instant};

use http::{Request, Response};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use metrics::{counter, histogram};
use thiserror::Error;

use crate::api::status_class;

/// Metric counting watch requests sent, by family and outcome.
const REQUEST_COUNT: &str = "vk.watch.requests.total";
/// Metric recording how long each watch request took, in seconds.
const REQUEST_DURATION: &str = "vk.watch.request.duration.seconds";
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

/// Count and time one request sent for `family`, labelled by fixed classes
/// only, so no path, repository, or credential reaches a metric.
pub(crate) fn record_request(
    family: &'static str,
    outcome: &Result<Response<Bytes>, HttpError>,
    started: Instant,
) {
    let (ended, status_class) = match outcome {
        Ok(response) => ("response", status_class(response.status().as_u16())),
        Err(HttpError::Timeout) => ("timeout", "none"),
        Err(HttpError::Transport) => ("transport", "none"),
        Err(HttpError::BodyTooLarge) => ("body_too_large", "none"),
    };
    let labels = [
        ("family", family),
        ("outcome", ended),
        ("status_class", status_class),
    ];
    counter!(REQUEST_COUNT, &labels).increment(1);
    histogram!(REQUEST_DURATION, &labels).record(started.elapsed().as_secs_f64());
    tracing::debug!(family, outcome = ended, status_class, "request finished");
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
    Stream(B),
    /// The server answered with an ordinary, collected response instead.
    Refused(Response<Bytes>),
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
                return Ok(Opened::Stream(HyperChunks(response.into_body())));
            }
            collect(response).await.map(Opened::Refused)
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
pub(crate) mod fake {
    //! A scripted transport that records what was sent.

    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::future::Future;

    use futures::future::lazy;

    use http::{Request, Response, StatusCode};
    use hyper::body::Bytes;

    use super::{Chunks, HttpError, HttpPort, Opened, StreamPort};

    /// A scripted stream body.
    #[derive(Debug, Default)]
    pub(crate) struct FakeBody {
        /// Pieces not yet delivered.
        chunks: VecDeque<Bytes>,
        /// Whether the body goes silent, instead of ending, after them.
        goes_silent: bool,
    }

    impl FakeBody {
        /// A body that delivers `chunks` and then ends.
        pub(crate) fn ending(chunks: &[&str]) -> Self {
            Self {
                chunks: chunks
                    .iter()
                    .map(|chunk| Bytes::from((*chunk).to_owned()))
                    .collect(),
                goes_silent: false,
            }
        }

        /// A body that delivers `chunks` and then says nothing more.
        pub(crate) fn silent(chunks: &[&str]) -> Self {
            Self {
                goes_silent: true,
                ..Self::ending(chunks)
            }
        }
    }

    impl Chunks for FakeBody {
        async fn chunk(&mut self) -> Result<Option<Bytes>, HttpError> {
            match self.chunks.pop_front() {
                Some(chunk) => Ok(Some(chunk)),
                None if self.goes_silent => std::future::pending().await,
                None => Ok(None),
            }
        }
    }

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
        /// Answers to stream requests not yet given.
        streams: RefCell<VecDeque<Result<Opened<FakeBody>, HttpError>>>,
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

        /// Queue an event stream for the next stream request.
        pub(crate) fn stream(&self, body: FakeBody) -> &Self {
            self.streams
                .borrow_mut()
                .push_back(Ok(Opened::Stream(body)));
            self
        }

        /// Queue a collected JSON reply for the next stream request.
        pub(crate) fn refuse_stream(&self, status: u16, body: &serde_json::Value) -> &Self {
            let response = Response::builder()
                .status(StatusCode::from_u16(status).expect("valid status"))
                .body(Bytes::from(body.to_string()))
                .expect("scripted response is well formed");
            self.streams
                .borrow_mut()
                .push_back(Ok(Opened::Refused(response)));
            self
        }

        /// Requests received so far.
        pub(crate) fn sent(&self) -> Vec<Sent> {
            self.sent.borrow().clone()
        }

        /// Record `request` as sent.
        fn record(&self, request: &Request<Bytes>) {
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
        }
    }

    impl StreamPort for FakeHttp {
        type Body = FakeBody;

        fn open(
            &self,
            request: Request<Bytes>,
        ) -> impl Future<Output = Result<Opened<FakeBody>, HttpError>> {
            lazy(move |_| {
                self.record(&request);
                self.streams
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or(Err(HttpError::Transport))
            })
        }
    }

    impl HttpPort for FakeHttp {
        fn send(
            &self,
            request: Request<Bytes>,
        ) -> impl Future<Output = Result<Response<Bytes>, HttpError>> {
            // Deferred to the first poll, as a real transport would be.
            lazy(move |_| {
                self.record(&request);
                self.replies
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or(Err(HttpError::Transport))
            })
        }
    }
}
