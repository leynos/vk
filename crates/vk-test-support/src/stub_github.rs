//! A loopback stand-in for the GitHub API that `vk watch` calls.
//!
//! The stub answers the requests a watch makes: the installation lookup,
//! the token exchange, the GraphQL checks query for a pull request, the
//! REST reads of a workflow run, and event subscriptions with their
//! streams. It records every request so that
//! tests can assert which credentials were presented, and it refuses reads
//! that do not carry the installation token it issued.

use crate::scripted_http::ProcessListener;
use http_body_util::{BodyExt, Full, Limited, combinators::UnsyncBoxBody};
use hyper::{
    HeaderMap, Request, Response, StatusCode,
    body::{Bytes, Incoming},
};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool};
/// Both ordinary replies and event streams use this response body.
type Reply = Response<UnsyncBoxBody<Bytes, std::convert::Infallible>>;

use serde_json::json;

#[path = "stub_checks.rs"]
mod checks;
#[path = "stub_config.rs"]
mod config;
#[path = "stub_events.rs"]
mod events;
#[path = "stub_policy.rs"]
mod policy;
#[path = "stub_quota.rs"]
mod quota;
#[path = "stub_runs.rs"]
mod runs;
pub use checks::Check;
pub use events::StreamStep;
pub use policy::PolicyScript;
pub use runs::{Job, RunState};

/// Installation token the stub issues.
pub const STUB_TOKEN: &str = "ghs_stubInstallationToken";
/// Commit the stub reports for the base branch.
pub const STUB_BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
/// Installation the stub reports for every repository.
pub const STUB_INSTALLATION_ID: u64 = 99;

/// One request the stub received.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// Request method.
    pub method: String,
    /// Request path.
    pub path: String,
    /// `Authorization` header value, or empty.
    pub authorization: String,
    /// Request body.
    pub body: String,
}

/// What the stub will answer and what it has seen.
#[derive(Default)]
struct State {
    /// Status for the installation lookup; 200 when unset.
    installation_status: Option<u16>,
    /// GraphQL pages to return in order; the last one repeats.
    pages: checks::Pages,
    /// Scripted reads of a workflow run.
    runs: runs::RunScript,
    /// Scripted rate-limit behaviour.
    quota: quota::Quota,
    /// Scripted event subscriptions and streams.
    events: events::EventScript,
    /// Policy of the base branch.
    policy: policy::PolicyScript,
    /// Requests received.
    requests: Vec<Recorded>,
}

/// A running stub server; it stops when dropped.
pub struct StubGitHub {
    /// Stop all connections before dropping shared state.
    listener: ProcessListener,
    /// Mutable request history and script.
    state: Arc<Mutex<State>>,
}

/// Lock the shared state, tolerating a panicked holder.
fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl StubGitHub {
    /// Start a stub on an unused loopback port.
    ///
    /// # Errors
    ///
    /// Returns an error when the listener cannot be started.
    pub fn start() -> io::Result<Self> {
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        let listener = ProcessListener::start(move |request| serve(request, Arc::clone(&shared)))?;
        Ok(Self { listener, state })
    }

    /// The origin to put in host configuration.
    #[must_use]
    pub fn origin(&self) -> String {
        format!("http://{}", self.listener.address)
    }

    /// Answer the installation lookup with `status` instead of success.
    pub fn fail_installation_lookup(&self, status: u16) {
        lock(&self.state).installation_status = Some(status);
    }

    /// Queue one complete page of checks for a pull request at `head`.
    pub fn enqueue_checks(&self, head: &str, checks: &[Check<'_>]) {
        self.enqueue_page(head, checks, None);
    }

    /// Queue one page of checks, with a cursor when more pages follow. A
    /// check is marked required when the policy scripted so far requires it,
    /// so script the policy first.
    pub fn enqueue_page(&self, head: &str, checks: &[Check<'_>], next_cursor: Option<&str>) {
        let mut state = lock(&self.state);
        let body = checks::page(head, checks, next_cursor, &|name| {
            state.policy.requires(name)
        });
        state.pages.push(body, next_cursor);
    }

    /// Queue one read of the workflow run in `state` with the given `jobs`.
    pub fn enqueue_run(&self, state: &RunState<'_>, jobs: &[Job<'_>]) {
        lock(&self.state).runs.push(state, jobs);
    }

    /// Meter GraphQL requests against an allowance of `points`, which each
    /// reply counts down and reports.
    pub fn grant_graphql(&self, points: u32) {
        lock(&self.state).quota.grant_graphql(points);
    }

    /// Refuse the next GraphQL request, asking for a wait of `seconds`.
    pub fn limit_next_graphql(&self, seconds: u32) {
        lock(&self.state).quota.limit_next_graphql(seconds);
    }

    /// Leave GraphQL requests unanswered, as requests in flight, for as
    /// long as the stub runs. Other requests are answered as usual.
    pub fn hold_graphql(&self) {
        lock(&self.state).quota.hold_graphql();
    }

    /// GraphQL requests received and not yet answered.
    #[must_use]
    pub fn graphql_in_flight(&self) -> usize {
        lock(&self.state).quota.in_flight()
    }

    /// Enrol the account in the Event Streams preview. The first stream
    /// attached follows `steps`; every stream then idles on heartbeats.
    pub fn stream_events(&self, steps: &[StreamStep]) {
        self.stream_events_with_close_gate(steps, None);
    }

    /// Script a close that waits for a test-owned progress signal.
    pub fn stream_events_with_close_gate(
        &self,
        steps: &[StreamStep],
        close_gate: Option<Arc<AtomicBool>>,
    ) {
        lock(&self.state).events.enable(steps, close_gate);
    }

    /// Enrol the account, but answer the stream request with plain JSON.
    pub fn answer_streams_with_json(&self) {
        lock(&self.state).events.enable_without_streams();
    }

    /// Change the policy of the base branch, which requires nothing until
    /// a test says otherwise.
    pub fn with_policy(&self, change: impl FnOnce(&mut PolicyScript)) {
        change(&mut lock(&self.state).policy);
    }

    /// Every request received so far.
    #[must_use]
    pub fn requests(&self) -> Vec<Recorded> {
        lock(&self.state).requests.clone()
    }

    /// Number of GraphQL requests received so far.
    #[must_use]
    pub fn graphql_requests(&self) -> usize {
        self.requests()
            .iter()
            .filter(|request| request.path == "/graphql")
            .count()
    }
}

/// Translate a bounded HTTP request into a GitHub model operation.
async fn serve(request: Request<Incoming>, state: Arc<Mutex<State>>) -> Reply {
    let (parts, body) = request.into_parts();
    let bytes = match bounded_body(body).await {
        Ok(bytes) => bytes,
        Err(status) => return error_reply(status),
    };
    let authorization = match authorization(&parts.headers) {
        Ok(value) => value,
        Err(status) => return error_reply(status),
    };
    let recorded = Recorded {
        method: parts.method.to_string(),
        path: parts.uri.to_string(),
        authorization,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    };
    if events::opens_stream(&recorded, &state) {
        return events::serve_stream(recorded, state);
    }
    if quota::is_held(&recorded, &state) {
        lock(&state).quota.note_held();
        return std::future::pending().await;
    }
    reply(&recorded, &state)
}

/// Bound fixture input and classify malformed bodies as HTTP rejections.
async fn bounded_body(body: Incoming) -> Result<Bytes, StatusCode> {
    Limited::new(body, 1_048_576)
        .collect()
        .await
        .map(http_body_util::Collected::to_bytes)
        .map_err(|error| {
            if error.is::<http_body_util::LengthLimitError>() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            }
        })
}

/// Preserve an absent header while refusing bytes that cannot be read as ASCII.
fn authorization(headers: &HeaderMap) -> Result<String, StatusCode> {
    headers
        .get("authorization")
        .map(|value| value.to_str().map(str::to_owned))
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| StatusCode::BAD_REQUEST)
}

/// Build a bounded error reply for an invalid scripted request or response.
fn error_reply(status: hyper::StatusCode) -> Reply {
    let mut response = Response::new(Full::new(Bytes::new()).boxed_unsync());
    *response.status_mut() = status;
    response
}

/// Keep metering headers paired with the scripted response.
fn reply(recorded: &Recorded, state: &Mutex<State>) -> Reply {
    let (status, body) = answer(recorded, state);
    let metering = lock(state).quota.take_headers();
    let Ok(status) = hyper::StatusCode::from_u16(status) else {
        return error_reply(hyper::StatusCode::INTERNAL_SERVER_ERROR);
    };
    let mut response = Response::new(Full::new(Bytes::from(body)).boxed_unsync());
    *response.status_mut() = status;
    response.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("application/json"),
    );
    response.headers_mut().insert(
        hyper::header::CONNECTION,
        hyper::header::HeaderValue::from_static("close"),
    );
    for line in metering.lines() {
        let Some((key, value)) = line.split_once(':') else {
            return error_reply(hyper::StatusCode::INTERNAL_SERVER_ERROR);
        };
        let (Ok(key), Ok(value)) = (
            key.parse::<hyper::header::HeaderName>(),
            value.trim().parse::<hyper::header::HeaderValue>(),
        ) else {
            return error_reply(hyper::StatusCode::INTERNAL_SERVER_ERROR);
        };
        response.headers_mut().append(key, value);
    }
    response
}

/// Record `request` and choose its status and body.
fn answer(request: &Recorded, state: &Mutex<State>) -> (u16, String) {
    let mut state = lock(state);
    state.requests.push(request.clone());
    let token_path = format!("/app/installations/{STUB_INSTALLATION_ID}/access_tokens");
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", path) if is_installation_lookup(path) => answer_lookup(request, &state),
        ("POST", path) if path == token_path => answer_token_exchange(request, &state),
        ("GET", path) if policy::PolicyRead::of(path).is_some() => answer_policy(request, &state),
        ("POST", "/graphql") => answer_graphql(request, &mut state),
        ("GET", path) if runs::is_run_path(path) => answer_run(request, &mut state),
        (_, path) if path.starts_with(events::SUBSCRIPTIONS) => {
            if presents_installation_token(request) {
                state.events.answer(request)
            } else {
                unauthorized()
            }
        }
        _ => not_found(),
    }
}

/// The reply to a read of something the stub does not serve.
fn not_found() -> (u16, String) {
    (404, json!({ "message": "Not Found" }).to_string())
}

/// Whether `path` is a repository installation lookup.
fn is_installation_lookup(path: &str) -> bool {
    path.starts_with("/repos/") && path.ends_with("/installation")
}

/// Whether `request` presents something shaped like an App JWT.
fn presents_app_jwt(request: &Recorded) -> bool {
    request
        .authorization
        .strip_prefix("Bearer ")
        .is_some_and(|token| token.split('.').count() == 3)
}

/// The reply to a request with missing or wrong credentials.
fn unauthorized() -> (u16, String) {
    (401, json!({ "message": "Bad credentials" }).to_string())
}

/// Answer the installation lookup.
fn answer_lookup(request: &Recorded, state: &State) -> (u16, String) {
    if !presents_app_jwt(request) {
        return unauthorized();
    }
    state.installation_status.map_or_else(
        || (200, json!({ "id": STUB_INSTALLATION_ID }).to_string()),
        |status| (status, json!({ "message": "Not Found" }).to_string()),
    )
}

/// Answer the token exchange.
fn answer_token_exchange(request: &Recorded, state: &State) -> (u16, String) {
    if !presents_app_jwt(request) {
        return unauthorized();
    }
    if !state.policy.grants(&request.body) {
        let message = "The permissions requested are not granted to this installation.";
        return (422, json!({ "message": message }).to_string());
    }
    let reply = json!({ "token": STUB_TOKEN, "expires_at": "2099-01-01T00:00:00Z" });
    (201, reply.to_string())
}

/// Whether `request` presents the installation token the stub issued.
fn presents_installation_token(request: &Recorded) -> bool {
    request.authorization == format!("Bearer {STUB_TOKEN}")
}

/// Answer a read of the base branch's rules or protection.
fn answer_policy(request: &Recorded, state: &State) -> (u16, String) {
    if !presents_installation_token(request) {
        return unauthorized();
    }
    policy::PolicyRead::of(&request.path).map_or_else(not_found, |part| state.policy.answer(part))
}

/// Answer a read of a workflow run or of its jobs.
fn answer_run(request: &Recorded, state: &mut State) -> (u16, String) {
    if !presents_installation_token(request) {
        return unauthorized();
    }
    state.runs.answer(&request.path)
}

/// Answer a GraphQL request with the next scripted page.
fn answer_graphql(request: &Recorded, state: &mut State) -> (u16, String) {
    if !presents_installation_token(request) {
        return unauthorized();
    }
    if let Some(refusal) = state.quota.refusal() {
        return refusal;
    }
    state.quota.meter_graphql();
    // The last page repeats, so a test scripts only the states it cares about.
    state.pages.answer(&request.body)
}

#[cfg(test)]
mod rejection_tests;
