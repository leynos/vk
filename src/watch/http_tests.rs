//! Loopback tests for the production Hyper transport.
//!
//! `HyperHttp` is the only watch transport that talks to a socket, so the
//! scripted fake cannot show that a real Hyper client maps an over-sized
//! body, an unanswered request, or a refused connection onto the right
//! [`HttpError`], nor that a real response head is classified as a stream or
//! a refusal. Each test starts a one-shot server on a loopback port and
//! drives the port against it.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use futures::stream;
use http::{Request, Response, StatusCode, header};
use http_body_util::{Full, StreamBody};
use hyper::body::{Bytes, Frame};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use tokio::net::TcpListener;

use super::{
    Chunks, HttpError, HttpPort, HyperHttp, MAX_RESPONSE_BODY_BYTES, Opened, REQUEST_TIMEOUT,
    StreamPort,
};

/// A GET request for `path` on the loopback server at `address`.
fn get(address: SocketAddr, path: &str) -> Request<Bytes> {
    Request::builder()
        .uri(format!("http://{address}{path}"))
        .body(Bytes::new())
        .expect("build a loopback request")
}

/// Start a loopback server answering its first request with `answer`.
///
/// The serving task is detached. The pooled client holds the other end of
/// the connection, so the task ends once the test drops the transport.
async fn serve<B>(answer: impl Fn() -> Response<B> + Send + 'static) -> SocketAddr
where
    B: hyper::body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the loopback server");
    let address = listener.local_addr().expect("read the loopback address");
    let _server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept one connection");
        let service = service_fn(move |_request| {
            let response = answer();
            async move { Ok::<_, Infallible>(response) }
        });
        let _ = auto::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(stream), service)
            .await;
    });
    address
}

/// Start a loopback server that accepts one connection and never answers.
///
/// The connection is held open past the request deadline, so the client
/// waits on a live but silent socket rather than seeing it close.
async fn serve_silently() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the silent server");
    let address = listener.local_addr().expect("read the silent address");
    let _server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept one connection");
        tokio::time::sleep(REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        drop(stream);
    });
    address
}

/// A response over the collection bound is rejected, not truncated.
#[tokio::test]
async fn send_reports_a_body_over_the_collection_bound() {
    let body = vec![b'x'; MAX_RESPONSE_BODY_BYTES + 1];
    let address = serve(move || {
        Response::builder()
            .status(StatusCode::OK)
            .body(Full::new(Bytes::from(body.clone())))
            .expect("build an oversized response")
    })
    .await;
    let hyper = HyperHttp::new();
    let error = hyper
        .send(get(address, "/x"))
        .await
        .expect_err("a response over the bound should fail");

    assert_eq!(
        error,
        HttpError::BodyTooLarge,
        "a body of `MAX_RESPONSE_BODY_BYTES + 1` bytes should map to `BodyTooLarge`"
    );
}

/// A server that accepts but never answers makes the deadline expire.
///
/// The runtime starts paused, so the 30-second `REQUEST_TIMEOUT` elapses in
/// virtual time as soon as the runtime is otherwise idle; the test does not
/// wait 30 real seconds. The server's own sleep past the deadline keeps the
/// socket open so the client waits rather than reading an end of stream.
#[tokio::test(start_paused = true)]
async fn send_reports_a_timeout_when_the_server_never_answers() {
    let address = serve_silently().await;
    let hyper = HyperHttp::new();
    let error = hyper
        .send(get(address, "/x"))
        .await
        .expect_err("an unanswered request should time out");

    assert_eq!(
        error,
        HttpError::Timeout,
        "a socket that accepts but never answers should map to `Timeout`"
    );
}

/// A connection refused at once is a transport failure, not a timeout.
#[tokio::test]
async fn send_reports_a_refused_connection_as_a_transport_failure() {
    // Binding and dropping frees the port, so connecting to its address is
    // refused immediately.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a temporary listener");
    let address = listener.local_addr().expect("read the temporary address");
    drop(listener);

    let hyper = HyperHttp::new();
    let error = hyper
        .send(get(address, "/x"))
        .await
        .expect_err("a refused connection should fail");

    assert_eq!(
        error,
        HttpError::Transport,
        "a refused connection should map to `Transport`, not `Timeout`"
    );
}

/// A declared event stream is streamed even with leading whitespace.
#[tokio::test]
async fn open_streams_a_response_whose_type_has_leading_whitespace() {
    let address = serve(|| {
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "  text/event-stream")
            .header("x-ratelimit-remaining", "321")
            .header("x-ratelimit-reset", "1700000000")
            .body(Full::new(Bytes::from_static(b"data: hi\n\n")))
            .expect("build a stream response")
    })
    .await;

    let hyper = HyperHttp::new();
    let opened = hyper
        .open(get(address, "/events"))
        .await
        .expect("open the stream");

    let Opened::Stream(head, _) = opened else {
        panic!("a 200 response typed `text/event-stream` after spaces should stream");
    };
    assert_eq!(
        head.headers()
            .get("x-ratelimit-remaining")
            .and_then(|value| value.to_str().ok()),
        Some("321"),
        "stream opening retains the remaining allowance"
    );
    assert_eq!(
        head.headers()
            .get("x-ratelimit-reset")
            .and_then(|value| value.to_str().ok()),
        Some("1700000000"),
        "stream opening retains its reset window"
    );
}

/// A non-stream refusal is collected and returned with its status.
#[tokio::test]
async fn open_collects_a_refused_response() {
    let address = serve(|| {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from_static(b"{\"message\":\"no\"}")))
            .expect("build a refusal")
    })
    .await;

    let hyper = HyperHttp::new();
    let opened = hyper
        .open(get(address, "/events"))
        .await
        .expect("open the refusal");
    let Opened::Collected(response) = opened else {
        panic!("a 404 should be collected as a refusal, not streamed");
    };

    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "the refusal should keep the server's status"
    );
    assert_eq!(
        response.body(),
        &Bytes::from_static(b"{\"message\":\"no\"}"),
        "the refusal should keep the server's whole body"
    );
}

/// A streamed body delivers its data frames and then reports the end.
#[tokio::test]
async fn chunks_yields_the_stream_body_then_ends() {
    let payload = "data: one\n\ndata: two\n\n";
    let address = serve(|| {
        let frames = vec![
            Ok::<_, Infallible>(Frame::data(Bytes::from_static(b"data: one\n\n"))),
            Ok::<_, Infallible>(Frame::data(Bytes::from_static(b"data: two\n\n"))),
        ];
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .body(StreamBody::new(stream::iter(frames)))
            .expect("build a chunked stream response")
    })
    .await;

    let hyper = HyperHttp::new();
    let opened = hyper
        .open(get(address, "/events"))
        .await
        .expect("open the stream");
    let Opened::Stream(_, mut chunks) = opened else {
        panic!("a 200 `text/event-stream` response should stream");
    };

    // The guard turns a body that never ends into a failure with a message,
    // rather than a test that hangs.
    let received = tokio::time::timeout(Duration::from_secs(10), async {
        let mut received = Vec::new();
        while let Some(piece) = chunks.chunk().await.expect("read the stream body") {
            received.extend_from_slice(&piece);
        }
        received
    })
    .await
    .expect("the stream body should end");

    assert_eq!(
        received,
        payload.as_bytes(),
        "the stream should deliver every data frame before reporting its end"
    );
}
