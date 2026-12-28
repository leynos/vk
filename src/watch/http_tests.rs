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

use crate::test_utils::scripted_http::{Listener, serve_loopback};
use futures::stream;
use http::{Request, Response, StatusCode, header};
use http_body_util::{Full, StreamBody};
use hyper::body::{Bytes, Frame};
use tokio::net::TcpListener;

use super::{
    Chunks, HttpError, HttpPort, HyperHttp, MAX_RESPONSE_BODY_BYTES, Opened, REQUEST_TIMEOUT,
    StreamPort,
};

/// A GET request for `path` on the loopback server at `address`.
fn get(address: SocketAddr, path: &str) -> http::Result<Request<Bytes>> {
    Request::builder()
        .uri(format!("http://{address}{path}"))
        .body(Bytes::new())
}

/// Keep ownership of the serving task until the transport assertions finish.
fn serve<B>(
    answer: impl Fn() -> Response<B> + Send + Sync + 'static,
) -> std::io::Result<(SocketAddr, Listener)>
where
    B: hyper::body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    serve_loopback(move |_| std::future::ready(answer()))
}

/// Start a loopback server that accepts one connection and never answers.
///
/// The connection is held open past the request deadline, so the client
/// waits on a live but silent socket rather than seeing it close.
async fn serve_silently() -> std::io::Result<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let _server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept one connection");
        tokio::time::sleep(REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        drop(stream);
    });
    Ok(address)
}

/// A response over the collection bound is rejected, not truncated.
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup propagates errors and test assertions report mismatches"
)]
async fn send_reports_a_body_over_the_collection_bound() -> Result<(), Box<dyn std::error::Error>> {
    let body = vec![b'x'; MAX_RESPONSE_BODY_BYTES + 1];
    let (address, listener) = serve(move || {
        Response::builder()
            .status(StatusCode::OK)
            .body(Full::new(Bytes::from(body.clone())))
            .expect("build an oversized response")
    })?;
    let hyper = HyperHttp::new();
    let error = hyper
        .send(get(address, "/x")?)
        .await
        .expect_err("a response over the bound should fail");

    assert_eq!(
        error,
        HttpError::BodyTooLarge,
        "a body of `MAX_RESPONSE_BODY_BYTES + 1` bytes should map to `BodyTooLarge`"
    );
    listener.shutdown().await;
    Ok(())
}

/// A server that accepts but never answers makes the deadline expire.
///
/// The runtime starts paused, so the 30-second `REQUEST_TIMEOUT` elapses in
/// virtual time as soon as the runtime is otherwise idle; the test does not
/// wait 30 real seconds. The server's own sleep past the deadline keeps the
/// socket open so the client waits rather than reading an end of stream.
#[tokio::test(start_paused = true)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup propagates errors and test assertions report mismatches"
)]
async fn send_reports_a_timeout_when_the_server_never_answers()
-> Result<(), Box<dyn std::error::Error>> {
    let address = serve_silently().await?;
    let hyper = HyperHttp::new();
    let error = hyper
        .send(get(address, "/x")?)
        .await
        .expect_err("an unanswered request should time out");

    assert_eq!(
        error,
        HttpError::Timeout,
        "a socket that accepts but never answers should map to `Timeout`"
    );
    Ok(())
}

/// A connection refused at once is a transport failure, not a timeout.
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup propagates errors and test assertions report mismatches"
)]
async fn send_reports_a_refused_connection_as_a_transport_failure()
-> Result<(), Box<dyn std::error::Error>> {
    // Binding and dropping frees the port, so connecting to its address is
    // refused immediately.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a temporary listener");
    let address = listener.local_addr().expect("read the temporary address");
    drop(listener);

    let hyper = HyperHttp::new();
    let error = hyper
        .send(get(address, "/x")?)
        .await
        .expect_err("a refused connection should fail");

    assert_eq!(
        error,
        HttpError::Transport,
        "a refused connection should map to `Transport`, not `Timeout`"
    );
    Ok(())
}

/// A declared event stream is streamed even with leading whitespace.
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup propagates errors and test assertions report mismatches"
)]
async fn open_streams_a_response_whose_type_has_leading_whitespace()
-> Result<(), Box<dyn std::error::Error>> {
    let (address, listener) = serve(|| {
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "  text/event-stream")
            .body(Full::new(Bytes::from_static(b"data: hi\n\n")))
            .expect("build a stream response")
    })?;

    let hyper = HyperHttp::new();
    let opened = hyper
        .open(get(address, "/events")?)
        .await
        .expect("open the stream");

    let Opened::Stream(_) = opened else {
        panic!("a 200 response typed `text/event-stream` after spaces should stream");
    };
    listener.shutdown().await;
    Ok(())
}

/// A non-stream refusal is collected and returned with its status.
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup propagates errors and test assertions report mismatches"
)]
async fn open_collects_a_refused_response() -> Result<(), Box<dyn std::error::Error>> {
    let (address, listener) = serve(|| {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from_static(b"{\"message\":\"no\"}")))
            .expect("build a refusal")
    })?;

    let hyper = HyperHttp::new();
    let opened = hyper
        .open(get(address, "/events")?)
        .await
        .expect("open the refusal");
    let Opened::Refused(response) = opened else {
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
    listener.shutdown().await;
    Ok(())
}

/// A streamed body delivers its data frames and then reports the end.
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup propagates errors and test assertions report mismatches"
)]
async fn chunks_yields_the_stream_body_then_ends() -> Result<(), Box<dyn std::error::Error>> {
    let payload = "data: one\n\ndata: two\n\n";
    let (address, listener) = serve(|| {
        let frames = vec![
            Ok::<_, Infallible>(Frame::data(Bytes::from_static(b"data: one\n\n"))),
            Ok::<_, Infallible>(Frame::data(Bytes::from_static(b"data: two\n\n"))),
        ];
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .body(StreamBody::new(stream::iter(frames)))
            .expect("build a chunked stream response")
    })?;

    let hyper = HyperHttp::new();
    let opened = hyper
        .open(get(address, "/events")?)
        .await
        .expect("open the stream");
    let Opened::Stream(mut chunks) = opened else {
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
    listener.shutdown().await;
    Ok(())
}
