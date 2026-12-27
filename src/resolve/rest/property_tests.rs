//! Property-test the REST reply boundary of the parent `rest` module.
//!
//! Generate Unicode bodies, both blank and not, and every HTTP status from 100
//! to 999. A reply is public and cannot be taken back, and `vk resolve` tells
//! the user whether it was posted, so no blank body may be sent and only a
//! successful status may count as acknowledged. Bodies go through
//! `post_reply` to a loopback server started here; statuses go straight to the
//! parent's response mapping.

use super::*;
use crate::ref_parser::RepoInfo;
use http::StatusCode;
use proptest::prelude::*;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use third_wheel::hyper::{
    Body, Request, Response, Server, body,
    service::{make_service_fn, service_fn},
};

/// Request bodies the stub server has received, in arrival order.
type Received = Arc<Mutex<Vec<Vec<u8>>>>;

/// Record one request body and acknowledge the reply.
async fn record(received: Received, request: Request<Body>) -> Result<Response<Body>, Infallible> {
    let bytes = body::to_bytes(request.into_body())
        .await
        .expect("request body");
    received.lock().expect("lock bodies").push(bytes.to_vec());
    let mut response = Response::new(Body::from("{}"));
    *response.status_mut() = third_wheel::hyper::StatusCode::CREATED;
    Ok(response)
}

/// Serve on a loopback port and return its origin.
fn serve(received: Received) -> String {
    let service = make_service_fn(move |_| {
        let received = Arc::clone(&received);
        async move {
            Ok::<_, Infallible>(service_fn(move |request| {
                record(Arc::clone(&received), request)
            }))
        }
    });
    let server = Server::bind(&"127.0.0.1:0".parse().expect("loopback address")).serve(service);
    let origin = format!("http://{}", server.local_addr());
    tokio::spawn(server);
    origin
}

/// One Unicode whitespace character, including those outside ASCII.
fn whitespace() -> impl Strategy<Value = char> {
    proptest::sample::select(vec![
        ' ', '\t', '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{a0}', '\u{2003}', '\u{3000}',
    ])
}

/// Blank bodies as often as bodies that may hold text within the padding.
fn reply_body() -> impl Strategy<Value = String> {
    let blank = proptest::collection::vec(whitespace(), 0..8);
    let mixed = proptest::collection::vec(prop_oneof![whitespace(), any::<char>()], 1..16);
    prop_oneof![blank, mixed].prop_map(|chars| chars.into_iter().collect())
}

#[test]
fn a_reply_is_sent_exactly_when_the_body_is_not_blank() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let received = Received::default();
    let origin = {
        let _context = runtime.enter();
        serve(Arc::clone(&received))
    };
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    proptest!(|(text in reply_body())| {
        received.lock().expect("lock bodies").clear();
        let posted = runtime.block_on(async {
            let second = Duration::from_secs(5);
            let rest = RestClient::new("token", Some(&origin), second, second)
                .expect("rest client");
            let reference = CommentRef {
                repo: &repo,
                pull_number: 1,
                comment_id: 42,
            };
            post_reply(&rest, reference, &text).await.expect("reply status")
        });
        let expected: Vec<Vec<u8>> = if text.trim().is_empty() {
            Vec::new()
        } else {
            vec![serde_json::to_vec(&json!({ "body": text.trim() })).expect("encode")]
        };
        let acknowledged = posted == ReplyOutcome::Posted;
        prop_assert_eq!(acknowledged, !expected.is_empty(), "acknowledgement for {:?}", text);
        prop_assert_eq!(
            received.lock().expect("lock bodies").clone(),
            expected,
            "requests for {:?}",
            text
        );
    });
}

/// Every valid status, drawing the two tolerated outcomes often enough that a
/// run cannot miss them.
fn reply_status() -> impl Strategy<Value = u16> {
    prop_oneof![Just(404_u16), 200_u16..300, 100_u16..1000]
}

proptest! {
    #[test]
    fn only_success_acknowledges_and_only_not_found_is_tolerated(code in reply_status()) {
        let status = StatusCode::from_u16(code).expect("generated standard status");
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
        let outcome = reply_result(attempt, reference, "/replies");
        match code {
            200..=299 => prop_assert!(matches!(outcome, Ok(ReplyOutcome::Posted)), "{code}: expected Posted, got {outcome:?}"),
            404 => prop_assert!(matches!(outcome, Ok(ReplyOutcome::NotPosted)), "{code}: expected NotPosted, got {outcome:?}"),
            _ => prop_assert!(outcome.is_err(), "{code}: expected an error, got {outcome:?}"),
        }
    }
}
