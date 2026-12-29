//! Integration tests for the capture adapter used by tests/resolve.rs.
//!
//! Requests above the one-MiB limit yield HTTP 413, while incomplete bodies
//! yield HTTP 400. Neither may reach the responder in tests/utils/capture.rs.
//! Both mutable-handler adapters must recover an installed poisoned handler.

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

#[tokio::test]
async fn incomplete_request_bypasses_responder() {
    let (address, handler, server) = start_mitm_capture().await.expect("bind capture server");
    let called = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&called);
    *handler.lock().expect("install responder") = Box::new(move |_| {
        observed.store(true, Ordering::SeqCst);
        hyper::Response::new(http_body_util::Full::new(bytes::Bytes::new()))
    });
    let mut client = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect");
    client.write_all(b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 20\r\nConnection: close\r\n\r\nx").await.expect("send truncated body");
    client.shutdown().await.expect("close write half");
    let mut response = String::new();
    client
        .read_to_string(&mut response)
        .await
        .expect("read rejection");
    server.shutdown().await;
    assert!(
        response.starts_with("HTTP/1.1 400 "),
        "expected read rejection: {response}"
    );
    assert!(
        !called.load(Ordering::SeqCst),
        "incomplete body reached responder"
    );
}

#[rstest::rstest]
#[case::capture(true)]
#[case::ordinary(false)]
#[tokio::test]
async fn poisoned_handler_still_serves_requests(#[case] capture: bool) {
    let (address, server) = if capture {
        let (address, handler, server) = start_mitm_capture().await.expect("bind capture");
        let _panic = std::thread::spawn(move || {
            let mut guard = handler.lock().expect("acquire handler");
            *guard = Box::new(|_| {
                hyper::Response::new(http_body_util::Full::new(bytes::Bytes::from_static(
                    b"recovered",
                )))
            });
            panic!("poison installed responder");
        })
        .join();
        (address, server)
    } else {
        let (address, handler, server) = super::start_mitm().await.expect("bind ordinary");
        let _panic = std::thread::spawn(move || {
            let mut guard = handler.lock().expect("acquire handler");
            *guard = Box::new(|_| {
                hyper::Response::new(http_body_util::Full::new(bytes::Bytes::from_static(
                    b"recovered",
                )))
            });
            panic!("poison installed responder");
        })
        .join();
        (address, server)
    };
    let mut client = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect");
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .expect("send request");
    let mut response = String::new();
    client
        .read_to_string(&mut response)
        .await
        .expect("read recovered handler");
    server.shutdown().await;
    assert!(
        response.starts_with("HTTP/1.1 200 "),
        "recovered handler must succeed: {response}"
    );
    assert!(
        response.ends_with("recovered"),
        "installed handler must answer: {response}"
    );
}
