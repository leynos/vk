//! Property-test the REST reply boundary of the parent `rest` module.
//!
//! Generate Unicode bodies, both blank and not, and try every HTTP status from
//! 100 to 999. A reply is public and cannot be taken back, and `vk resolve` tells
//! the user whether it was posted, so no blank body may be sent and only a
//! successful status may count as acknowledged. Bodies go through
//! `post_reply` to a loopback server started here; statuses go straight to the
//! parent's recording and response mapping, which must tell the same story.

use super::*;
use crate::ref_parser::RepoInfo;
use http::StatusCode;
use metrics::with_local_recorder;
use metrics_util::debugging::{DebugValue, DebuggingRecorder};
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

/// Record and map one response as `post_reply` does, returning the command
/// result and the `outcome` and `failure_category` of each recorded attempt.
fn record_and_map(status: StatusCode) -> (Result<ReplyOutcome, VkError>, Vec<(String, String)>) {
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
    let recorder = DebuggingRecorder::new();
    let snapshotter = recorder.snapshotter();
    let result = with_local_recorder(&recorder, || {
        record_reply_attempt(Instant::now(), &attempt);
        reply_result(attempt, reference, "/replies")
    });
    let attempts = snapshotter
        .snapshot()
        .into_vec()
        .into_iter()
        .filter(|(key, ..)| key.key().name() == "vk.resolve.rest_reply.requests.total")
        .flat_map(|(key, _, _, value)| {
            let label = |name: &str| {
                key.key()
                    .labels()
                    .find(|label| label.key() == name)
                    .map_or_else(String::new, |label| label.value().to_owned())
            };
            let labels = (label("outcome"), label("failure_category"));
            let count = match value {
                DebugValue::Counter(count) => usize::try_from(count).expect("small count"),
                _ => 0,
            };
            std::iter::repeat_n(labels, count)
        })
        .collect();
    (result, attempts)
}

/// Every valid status, not a sample: one wrong code among 900 is easy for a
/// generator to miss.
#[test]
fn the_recorded_attempt_agrees_with_the_command_result() {
    for code in 100_u16..1000 {
        let status = StatusCode::from_u16(code).expect("standard status");
        let (result, recorded) = record_and_map(status);
        let (outcome, failure_category) = match &result {
            Ok(ReplyOutcome::Posted) => ("success", "none"),
            Ok(ReplyOutcome::NotPosted) => ("not_found", "none"),
            Err(_) => ("failure", "http_status"),
        };
        assert_eq!(
            recorded,
            vec![(outcome.to_owned(), failure_category.to_owned())],
            "{code}: one attempt must be recorded, matching {result:?}"
        );
        assert_eq!(
            matches!(result, Ok(ReplyOutcome::Posted)),
            (200..300).contains(&code),
            "{code}: only a 2xx status may be reported as posted"
        );
        assert_eq!(
            matches!(result, Ok(ReplyOutcome::NotPosted)),
            code == 404,
            "{code}: only 404 may be tolerated"
        );
    }
}
