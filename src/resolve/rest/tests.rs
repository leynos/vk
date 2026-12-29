//! Verify the REST reply boundary against an active loopback listener.

use super::{RestClient, post_reply};
use crate::ref_parser::RepoInfo;
use crate::resolve::CommentRef;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Request, Response, body::Incoming, service::service_fn};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto,
};
use std::{convert::Infallible, time::Duration};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};

fn capture_next_request(
    listener: TcpListener,
) -> (JoinHandle<()>, mpsc::UnboundedReceiver<(String, Bytes)>) {
    let (sender, received) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept nonblank reply");
        let service = service_fn(move |request: Request<Incoming>| {
            let sender = sender.clone();
            async move {
                let route = request.uri().path().to_owned();
                let body = request
                    .into_body()
                    .collect()
                    .await
                    .expect("read REST body")
                    .to_bytes();
                sender
                    .send((route, body))
                    .expect("send captured REST request");
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::new())))
            }
        });
        let _ = auto::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(stream), service)
            .await;
    });
    (server, received)
}

#[tokio::test]
async fn blank_reply_skips_an_active_listener_but_nonblank_reply_reaches_it() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind REST listener");
    let address = listener.local_addr().expect("get REST address");
    let rest = RestClient::new(
        "token",
        Some(&format!("http://{address}")),
        Duration::from_millis(200),
        Duration::from_secs(1),
    )
    .expect("build REST client");
    let repo = RepoInfo {
        owner: "octocat".into(),
        name: "hello-world".into(),
    };
    let reference = CommentRef {
        repo: &repo,
        pull_number: 1,
        comment_id: 42,
    };

    let was_posted = post_reply(&rest, reference, " \t\n")
        .await
        .expect("blank reply is a successful skip");
    assert!(!was_posted, "a blank reply must report no posted request");
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err(),
        "a blank reply must leave the listener untouched"
    );

    let (server, mut received) = capture_next_request(listener);
    let was_posted = post_reply(&rest, reference, " actual ")
        .await
        .expect("nonblank reply reaches listener");
    assert!(
        was_posted,
        "an acknowledged nonblank reply must report success"
    );
    let (route, body) = tokio::time::timeout(Duration::from_secs(1), received.recv())
        .await
        .expect("listener receives nonblank request")
        .expect("captured REST request");
    assert_eq!(
        route, "/repos/octocat/hello-world/pulls/1/comments/42/replies",
        "nonblank reply must use the REST reply route"
    );
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("decode JSON body");
    assert_eq!(
        payload.get("body").and_then(serde_json::Value::as_str),
        Some("actual"),
        "reply body must be trimmed"
    );
    server.abort();
    let _ = server.await;
}

/// Spawn an isolated process so native root overrides cannot affect other tests.
#[test]
#[cfg(target_os = "linux")]
fn native_root_loading_failure_is_reported() {
    let roots = tempfile::tempdir().expect("create empty certificate store");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "resolve::rest::tests::empty_native_store_child",
            "--ignored",
        ])
        .env("SSL_CERT_FILE", roots.path().join("missing.pem"))
        .env("SSL_CERT_DIR", roots.path())
        .output()
        .expect("run isolated native trust test");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "the subprocess must execute the selected native-root regression: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        output.status.success(),
        "native trust child must pass: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// Invoked by the parent test with an empty native certificate store.
#[test]
#[ignore = "requires the isolated empty certificate store supplied by the parent"]
#[cfg(target_os = "linux")]
fn empty_native_store_child() {
    let result = RestClient::new(
        "token",
        None,
        Duration::from_secs(1),
        Duration::from_secs(1),
    );
    assert!(
        matches!(result, Err(crate::VkError::RequestContext { ref context, .. }) if context.as_ref() == "load native certificate roots"),
        "an unusable native trust store must fail before dispatch"
    );
}
