//! Verify the REST reply boundary against an active loopback listener.
//!
//! A reply is public and cannot be withdrawn, so a blank one must send no
//! request, and a non-blank one must reach the REST route with a trimmed JSON
//! body and report success. The tests use `post_reply` and `RestClient` from
//! the parent `rest` module against a loopback listener, and `reply_result`
//! with `classify_reply_status` for the acknowledgement table.
//!
//! The property over reply bodies and the check of every status from 100 to 999
//! are in `rest/property_tests.rs`. The status-class boundary table is in
//! `rest_invariants.rs`.

use super::{
    ReplyAttemptOutcome, ReplyOutcome, RestClient, classify_reply_status, post_reply, reply_result,
};
use crate::ref_parser::RepoInfo;
use crate::resolve::CommentRef;
use bytes::Bytes;
use http::StatusCode;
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

    let was_posted = post_reply(&rest, reference, "")
        .await
        .expect("empty reply is a successful skip");
    assert_eq!(
        was_posted,
        ReplyOutcome::NotPosted,
        "an empty reply must report no posted request"
    );
    let was_posted = post_reply(&rest, reference, " \t\n")
        .await
        .expect("blank reply is a successful skip");
    assert_eq!(
        was_posted,
        ReplyOutcome::NotPosted,
        "a blank reply must report no posted request"
    );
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
    assert_eq!(
        was_posted,
        ReplyOutcome::Posted,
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

#[rstest::rstest]
#[case(StatusCode::NOT_FOUND, ReplyOutcome::NotPosted)]
#[case(StatusCode::OK, ReplyOutcome::Posted)]
#[case(StatusCode::CREATED, ReplyOutcome::Posted)]
#[case(StatusCode::NO_CONTENT, ReplyOutcome::Posted)]
fn response_reports_acknowledgement(#[case] status: StatusCode, #[case] expected: ReplyOutcome) {
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let reference = CommentRef {
        repo: &repo,
        pull_number: 1,
        comment_id: 42,
    };
    let attempt = ReplyAttemptOutcome::Response {
        status,
        result: classify_reply_status(status),
    };
    let posted = reply_result(attempt, reference, "/replies").expect("nonfatal reply status");
    assert_eq!(
        posted, expected,
        "acknowledgement must reflect HTTP {status}"
    );
}
