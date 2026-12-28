//! Scripted GraphQL client fixture shared with command integration tests.

use super::scripted_http::{ScriptedReply, ScriptedServer};
use crate::api::{GraphQLClient, RetryConfig};
use serde_json::Value;
use std::sync::{Arc, Mutex, atomic::AtomicUsize};
use tokio::time::Duration;

/// GraphQL client and observables for one loopback server.
pub struct TestClient {
    /// Client targeting the scripted server.
    pub client: GraphQLClient,
    /// Server task to abort after the test.
    pub join: vk::test_utils::scripted_http::Listener,
    /// Number of received HTTP requests.
    pub hits: Arc<AtomicUsize>,
    /// Parsed JSON request bodies in arrival order.
    pub requests: Arc<Mutex<Vec<Value>>>,
}

/// Start a GraphQL server returning each body in order.
///
/// # Errors
///
/// Propagates listener binding and client construction failures.
///
/// # Examples
///
/// In a Tokio test, `start_server(vec![r#"{"data":{}}"#.to_owned()])`
/// returns a client and a server task that the caller can abort.
pub fn start_server(responses: Vec<String>) -> Result<TestClient, Box<dyn std::error::Error>> {
    start_scripted(
        responses
            .into_iter()
            .map(|body| ScriptedReply::json(200, body))
            .collect(),
    )
}

/// Start a GraphQL client against an exact response script.
/// For example, a 503 response followed by a 200 response exercises the
/// client's retry path while `hits` records both attempts.
pub(crate) fn start_scripted(
    responses: Vec<ScriptedReply>,
) -> Result<TestClient, Box<dyn std::error::Error>> {
    start_scripted_with_fallback(responses, ScriptedReply::json(200, "{}"))
}

/// Start a script whose exhausted responses preserve the requested status.
/// For example, retries after a 503 response continue to receive 503.
pub(crate) fn start_scripted_with_fallback(
    responses: Vec<ScriptedReply>,
    fallback: ScriptedReply,
) -> Result<TestClient, Box<dyn std::error::Error>> {
    let server = ScriptedServer::start_with_fallback(responses, fallback)?;
    let retry = RetryConfig {
        base_delay: Duration::from_millis(1),
        jitter: false,
        ..RetryConfig::default()
    };
    let client = GraphQLClient::with_endpoint_retry("token", server.url(), None, retry)?;
    Ok(TestClient {
        client,
        join: server.join,
        hits: server.hits,
        requests: server.requests,
    })
}
