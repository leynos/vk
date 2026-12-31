//! Provide test implementations of `HttpPort` and `StreamPort` from watch/http.rs.
//! Scripted queues return collected replies or chunks and can stall a body to
//! exercise accounting and timeout paths without network timing.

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

    /// Record a request when polled and consume one answer from its own queue.
    ///
    /// For example, a queued stream response is consumed only by `open`,
    /// while a queued JSON response is consumed only by `send`.
    fn scripted_request<'a, T>(
        &'a self,
        request: Request<Bytes>,
        responses: &'a RefCell<VecDeque<Result<T, HttpError>>>,
    ) -> impl Future<Output = Result<T, HttpError>> + 'a {
        lazy(move |_| {
            self.record(&request);
            responses
                .borrow_mut()
                .pop_front()
                .unwrap_or(Err(HttpError::Transport))
        })
    }
}

impl StreamPort for FakeHttp {
    type Body = FakeBody;

    fn open(
        &self,
        request: Request<Bytes>,
    ) -> impl Future<Output = Result<Opened<FakeBody>, HttpError>> {
        self.scripted_request(request, &self.streams)
    }
}

impl HttpPort for FakeHttp {
    fn send(
        &self,
        request: Request<Bytes>,
    ) -> impl Future<Output = Result<Response<Bytes>, HttpError>> {
        self.scripted_request(request, &self.replies)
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

#[cfg(test)]
mod tests {
    //! Guard the scripted transport's queue ownership and polling boundary.

    use super::*;
    use serde_json::json;

    /// Build one request whose recorded URL identifies the call.
    fn request(path: &str) -> Request<Bytes> {
        Request::builder()
            .uri(format!("https://api.github.com/{path}"))
            .body(Bytes::new())
            .expect("test request has a valid URI")
    }

    #[tokio::test]
    async fn send_and_open_consume_only_when_polled() {
        let http = FakeHttp::default();
        http.reply(200, &json!({"ok": true}));
        http.stream(FakeBody::ending(&[]));

        let unopened_reply = http.send(request("unpolled-reply"));
        let unopened_stream = http.open(request("unpolled-stream"));
        assert!(http.sent().is_empty(), "creating a future sends no request");
        drop(unopened_reply);
        drop(unopened_stream);

        let reply = http
            .send(request("reply"))
            .await
            .expect("queued JSON reply");
        assert_eq!(reply.status(), StatusCode::OK, "send uses the reply queue");
        let stream = http.open(request("stream")).await.expect("queued stream");
        assert!(
            matches!(stream, Opened::Stream(_, _)),
            "open uses the stream queue"
        );
        let sent = http.sent();
        let urls: Vec<_> = sent.iter().map(|request| request.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://api.github.com/reply",
                "https://api.github.com/stream"
            ],
            "only polled requests are recorded in call order"
        );
    }
}
