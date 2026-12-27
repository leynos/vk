//! A malformed request must not stop the shared watch listener.

use super::*;
use hyper_util::{client::legacy::Client, rt::TokioExecutor};

#[tokio::test]
async fn oversized_body_is_rejected_and_next_request_is_served() {
    let stub = StubGitHub::start().expect("start loopback stub");
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let oversized = Request::post(stub.origin())
        .body(Full::new(Bytes::from(vec![b'x'; 1_048_577])))
        .expect("build oversized request");
    let first = client.request(oversized).await.expect("receive rejection");
    assert_eq!(
        first.status(),
        StatusCode::PAYLOAD_TOO_LARGE,
        "body limit must return 413"
    );
    let next = Request::get(stub.origin())
        .body(Full::new(Bytes::new()))
        .expect("build follow-up request");
    let second = client
        .request(next)
        .await
        .expect("listener must survive rejection");
    assert_ne!(
        second.status(),
        StatusCode::PAYLOAD_TOO_LARGE,
        "follow-up must be served"
    );
}

#[tokio::test]
async fn non_ascii_authorization_is_rejected_without_stopping_listener() {
    let stub = StubGitHub::start().expect("start loopback stub");
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let value =
        hyper::header::HeaderValue::from_bytes(b"Bearer \xff").expect("construct non-ASCII header");
    let malformed = Request::post(stub.origin())
        .header("authorization", value)
        .body(Full::new(Bytes::new()))
        .expect("build malformed request");
    let first = client.request(malformed).await.expect("receive rejection");
    assert_eq!(
        first.status(),
        StatusCode::BAD_REQUEST,
        "non-ASCII header must return 400"
    );
    let next = Request::get(stub.origin())
        .body(Full::new(Bytes::new()))
        .expect("build follow-up request");
    let second = client
        .request(next)
        .await
        .expect("listener must survive rejection");
    assert_ne!(
        second.status(),
        StatusCode::BAD_REQUEST,
        "follow-up must be served"
    );
}
