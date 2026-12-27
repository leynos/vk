//! A failed capture must never reach the responder as a valid empty request.

use super::start_mitm_capture;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[tokio::test]
async fn oversized_request_bypasses_responder() {
    let (address, handler, server) = start_mitm_capture().await.expect("bind capture server");
    let called = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&called);
    *handler.lock().expect("install responder") = Box::new(move |_| {
        observed.store(true, Ordering::SeqCst);
        hyper::Response::new(http_body_util::Full::new(bytes::Bytes::new()))
    });
    let mut client = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect to capture server");
    let payload = vec![b'x'; 1_048_577];
    let headers = format!(
        "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    client
        .write_all(headers.as_bytes())
        .await
        .expect("send request headers");
    client
        .write_all(&payload)
        .await
        .expect("send oversized request");
    let mut response = String::new();
    client
        .read_to_string(&mut response)
        .await
        .expect("read rejection");
    server.shutdown().await;
    assert!(
        !called.load(Ordering::SeqCst),
        "oversized request reached responder"
    );
    assert!(
        response.starts_with("HTTP/1.1 413 "),
        "expected rejection, got {response}"
    );
}
