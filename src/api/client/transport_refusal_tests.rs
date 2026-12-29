//! Interrupted GraphQL refusal coverage through the public client boundary.

use super::{loopback_retry, start_loopback_server, stop_loopback_server};
use crate::{VkError, api::GraphQLClient, github_rate_limit::RateLimitError};
use bytes::Bytes;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use third_wheel::hyper::{Body, Response, StatusCode, body::to_bytes};
use tokio::time::Duration;

#[tokio::test]
async fn interrupted_refusal_keeps_typed_source_and_stops_retries() {
    let requests = Arc::new(AtomicUsize::new(0));
    let senders = Arc::new(Mutex::new(Vec::new()));
    let request_count = Arc::clone(&requests);
    let sender_tasks = Arc::clone(&senders);
    let (address, server_task) = start_loopback_server(move |request| {
        let request_count = Arc::clone(&request_count);
        let sender_tasks = Arc::clone(&sender_tasks);
        async move {
            to_bytes(request.into_body())
                .await
                .expect("collect submitted request");
            request_count.fetch_add(1, Ordering::SeqCst);
            let (mut sender, body) = Body::channel();
            let task = tokio::spawn(async move {
                sender
                    .send_data(Bytes::from_static(b"{\"data\":"))
                    .await
                    .expect("send non-oversized partial body");
                sender.abort();
            });
            sender_tasks.lock().expect("lock sender tasks").push(task);
            Ok::<_, Infallible>(
                Response::builder()
                    .status(StatusCode::TOO_MANY_REQUESTS)
                    .header("retry-after", "120")
                    .body(body)
                    .expect("build interrupted refusal"),
            )
        }
    });
    let mut retry = loopback_retry(Duration::from_secs(1));
    retry.attempts = 2;
    let client =
        GraphQLClient::with_endpoint_retry("token", format!("http://{address}"), None, retry)
            .expect("build retry-enabled client");
    let payload = json!({"query": "query Interrupted { viewer { login } }", "variables": {}, "operationName": "Interrupted"});
    let outcome = client.run_payload::<Value>(&payload, "Interrupted").await;
    stop_loopback_server(server_task).await;
    let tasks = std::mem::take(&mut *senders.lock().expect("lock completed sender tasks"));
    for task in tasks {
        task.await.expect("partial body sender completes");
    }
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "authoritative refusal must stop the enabled retry policy"
    );
    assert_interrupted_refusal(outcome);
}

/// Check that the refusal retains both classification and the original body error.
fn assert_interrupted_refusal(outcome: Result<Value, VkError>) {
    let VkError::RequestContext { source, .. } = outcome.expect_err("interrupted refusal fails")
    else {
        panic!("interrupted refusal must retain request context")
    };
    let refusal = source
        .downcast_ref::<RateLimitError>()
        .expect("typed refusal source");
    assert_eq!(refusal.status, 429, "preserve authoritative HTTP status");
    assert_eq!(
        refusal.retry_after_seconds,
        Some(120),
        "preserve server delay"
    );
    let failure = refusal
        .collection_failure
        .as_ref()
        .expect("preserve collection failure");
    let VkError::RequestContext { source, .. } = failure
        .downcast_ref::<VkError>()
        .expect("preserve typed original request error")
    else {
        panic!("original body error must retain request context")
    };
    assert!(
        source.is::<hyper::Error>(),
        "preserve typed non-size Hyper body error: {source:?}"
    );
}
