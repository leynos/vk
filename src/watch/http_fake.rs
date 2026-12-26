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
        self.stream_with_head(Response::new(Bytes::new()), body)
    }
    /// Supply the same response head that the live listener preserves.
    pub(crate) fn stream_with_head(&self, head: Response<Bytes>, body: FakeBody) -> &Self {
        self.streams
            .borrow_mut()
            .push_back(Ok(Opened::Stream(head, body)));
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
            .push_back(Ok(Opened::Collected(response)));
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

/// A transport whose requests and stream openings never finish.
pub(crate) struct Stalled;

impl HttpPort for Stalled {
    async fn send(&self, _request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        std::future::pending().await
    }
}

impl StreamPort for Stalled {
    type Body = FakeBody;

    async fn open(&self, _request: Request<Bytes>) -> Result<Opened<FakeBody>, HttpError> {
        std::future::pending().await
    }
}
