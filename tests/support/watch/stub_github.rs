//! A loopback stand-in for the GitHub API that `vk watch` calls.
//!
//! The stub answers the requests a watch makes: the installation lookup,
//! the token exchange, the GraphQL checks query for a pull request, the
//! REST reads of a workflow run, and event subscriptions with their
//! streams. It records every request so that
//! tests can assert which credentials were presented, and it refuses reads
//! that do not carry the installation token it issued.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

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
#[path = "stub_request.rs"]
mod request;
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
    /// Command GraphQL responses to return in order.
    command_pages: VecDeque<String>,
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
    /// Address the stub listens on.
    address: SocketAddr,
    /// Shared script and record.
    state: Arc<Mutex<State>>,
    /// Tells the accept loop to stop.
    is_stopping: Arc<AtomicBool>,
    /// Accept loop.
    worker: Option<JoinHandle<()>>,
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
    /// # Panics
    ///
    /// Panics when the listener cannot be bound.
    #[must_use]
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub listener");
        let address = listener.local_addr().expect("stub listener address");
        let state = Arc::new(Mutex::new(State::default()));
        let is_stopping = Arc::new(AtomicBool::new(false));
        let worker = {
            let state = Arc::clone(&state);
            let is_stopping = Arc::clone(&is_stopping);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if is_stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Ok(stream) = stream {
                        // A malformed or abandoned connection only affects
                        // the client that made it.
                        let _ignored = serve(stream, &state, &is_stopping);
                    }
                }
            })
        };
        Self {
            address,
            state,
            is_stopping,
            worker: Some(worker),
        }
    }

    /// The origin to put in host configuration.
    #[must_use]
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Answer the installation lookup with `status` instead of success.
    pub fn fail_installation_lookup(&self, status: u16) {
        lock(&self.state).installation_status = Some(status);
    }

    /// Queue one raw GraphQL response for a one-shot command.
    #[allow(
        dead_code,
        reason = "shared support used by the App command process tests"
    )]
    pub fn enqueue_graphql(&self, body: &serde_json::Value) {
        lock(&self.state).command_pages.push_back(body.to_string());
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
        lock(&self.state).events.enable(steps);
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

impl Drop for StubGitHub {
    fn drop(&mut self) {
        self.is_stopping.store(true, Ordering::SeqCst);
        // Wake the accept loop so that it notices the flag.
        drop(TcpStream::connect(self.address));
        // Taken before joining: a stream still running locks the state.
        let streams = lock(&self.state).events.take_workers();
        let held = lock(&self.state).quota.take_workers();
        for worker in self.worker.take().into_iter().chain(streams).chain(held) {
            drop(worker.join());
        }
    }
}

/// Read one request from `stream`, record it, and answer it.
fn serve(
    stream: TcpStream,
    state: &Arc<Mutex<State>>,
    is_stopping: &Arc<AtomicBool>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return Ok(());
    };
    let request::Headers {
        authorization,
        content_length,
    } = request::Headers::read(&mut reader)?;
    let mut body = vec![0_u8; content_length];
    reader.read_exact(&mut body)?;
    let recorded = Recorded {
        method: method.to_owned(),
        path: path.to_owned(),
        authorization,
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    let stream = reader.into_inner();
    if events::opens_stream(&recorded, state) {
        return events::serve_stream(stream, recorded, state, Arc::clone(is_stopping));
    }
    if quota::is_held(&recorded, state) {
        quota::park(stream, recorded, state, is_stopping);
        return Ok(());
    }
    reply(stream, &recorded, state)
}

/// Record `recorded`, and answer it on `stream`.
fn reply(mut stream: TcpStream, recorded: &Recorded, state: &Mutex<State>) -> std::io::Result<()> {
    let (status, reply) = answer(recorded, state);
    let metering = lock(state).quota.take_headers();
    write!(
        stream,
        "HTTP/1.1 {status} Stub\r\ncontent-type: application/json\r\n{metering}content-length: {}\r\nconnection: close\r\n\r\n{reply}",
        reply.len()
    )?;
    stream.flush()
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
    if let Some(body) = state.command_pages.pop_front() {
        return (200, body);
    }
    // The last page repeats, so a test scripts only the states it cares about.
    state.pages.answer(&request.body)
}
