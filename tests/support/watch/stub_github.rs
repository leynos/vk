//! A loopback stand-in for the GitHub API that `vk watch` calls.
//!
//! The stub answers the requests a polling watch makes: the installation
//! lookup, the token exchange, the GraphQL checks query for a pull request,
//! and the REST reads of a workflow run. It records every request so that
//! tests can assert which credentials were presented, and it refuses reads
//! that do not carry the installation token it issued.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde_json::{Value, json};

use crate::watch_support::{WatchRun, WatchSandbox};

#[path = "stub_runs.rs"]
mod runs;
pub use runs::{Job, RunState};

/// Installation token the stub issues.
pub const STUB_TOKEN: &str = "ghs_stubInstallationToken";
/// Commit the stub reports for the base branch.
pub const STUB_BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
/// Installation the stub reports for every repository.
pub const STUB_INSTALLATION_ID: u64 = 99;

/// Parse a run's stdout as exactly one JSON document followed by a newline.
///
/// # Panics
///
/// Panics when stdout is not one newline-terminated JSON document.
#[must_use]
pub fn stdout_document(run: &WatchRun) -> Value {
    assert_eq!(
        run.stdout.matches('\n').count(),
        1,
        "stdout must hold exactly one line: {:?}",
        run.stdout
    );
    serde_json::from_str(&run.stdout).expect("stdout must be one JSON document")
}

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

/// One check to report: name, status, and conclusion.
pub type Check<'a> = (&'a str, &'a str, Option<&'a str>);

/// What the stub will answer and what it has seen.
#[derive(Default)]
struct State {
    /// Status for the installation lookup; 200 when unset.
    installation_status: Option<u16>,
    /// GraphQL bodies to return in order; the last one repeats.
    pages: VecDeque<String>,
    /// Scripted reads of a workflow run.
    runs: runs::RunScript,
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
                        let _ignored = serve(stream, &state);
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

    /// Point the sandbox's trusted host configuration at this stub.
    ///
    /// Writes `watch-host.toml` and an owner-only copy of the throwaway key
    /// into the sandbox's configuration directory, with a polling interval
    /// short enough for tests.
    ///
    /// # Panics
    ///
    /// Panics when the files cannot be written.
    pub fn configure(&self, sandbox: &WatchSandbox) {
        let directory = sandbox.home().join(".config").join("vk");
        Dir::create_ambient_dir_all(&directory, ambient_authority())
            .expect("create sandbox configuration directory");
        let config = Dir::open_ambient_dir(&directory, ambient_authority())
            .expect("open sandbox configuration directory");
        let fixtures = Dir::open_ambient_dir(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/watch"),
            ambient_authority(),
        )
        .expect("open watch fixtures");
        let key = fixtures
            .read_to_string("throwaway-app-key.private.txt")
            .expect("read throwaway key");
        config.write("app-key.txt", key).expect("write key copy");
        restrict_to_owner(&config, "app-key.txt");
        let host = format!(
            concat!(
                "app_id = 6169914\n",
                "private_key_path = \"app-key.txt\"\n",
                "api_origin = \"{}\"\n",
                "poll_interval_min = \"20ms\"\n",
                "poll_interval_max = \"40ms\"\n",
            ),
            self.origin()
        );
        config
            .write("watch-host.toml", host)
            .expect("write host configuration");
    }

    /// Answer the installation lookup with `status` instead of success.
    pub fn fail_installation_lookup(&self, status: u16) {
        lock(&self.state).installation_status = Some(status);
    }

    /// Queue one complete page of checks for a pull request at `head`.
    pub fn enqueue_checks(&self, head: &str, checks: &[Check<'_>]) {
        self.enqueue_page(head, checks, None);
    }

    /// Queue one page of checks, with a cursor when more pages follow.
    pub fn enqueue_page(&self, head: &str, checks: &[Check<'_>], next_cursor: Option<&str>) {
        let nodes: Vec<Value> = checks
            .iter()
            .map(|(name, status, conclusion)| {
                json!({
                    "__typename": "CheckRun",
                    "name": name,
                    "status": status,
                    "conclusion": conclusion,
                    "detailsUrl": format!("https://ci.example/{name}"),
                    "checkSuite": { "app": { "slug": "actions" } }
                })
            })
            .collect();
        let body = json!({ "data": {
            "repository": { "pullRequest": {
                "state": "OPEN",
                "headRefOid": head,
                "baseRefName": "main",
                "baseRefOid": STUB_BASE,
                "commits": { "nodes": [ { "commit": {
                    "oid": head,
                    "statusCheckRollup": { "contexts": {
                        "pageInfo": {
                            "hasNextPage": next_cursor.is_some(),
                            "endCursor": next_cursor
                        },
                        "nodes": nodes
                    } }
                } } ] }
            } },
            "rateLimit": { "cost": 1, "remaining": 4999 }
        } });
        lock(&self.state).pages.push_back(body.to_string());
    }

    /// Queue one read of the workflow run in `state` with the given `jobs`.
    pub fn enqueue_run(&self, state: &RunState<'_>, jobs: &[Job<'_>]) {
        lock(&self.state).runs.push(state, jobs);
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
        if let Some(worker) = self.worker.take() {
            drop(worker.join());
        }
    }
}

/// Remove group and other access, as `vk watch` requires of a key.
#[cfg(unix)]
fn restrict_to_owner(directory: &Dir, name: &str) {
    use cap_std::fs::{Permissions, PermissionsExt};

    directory
        .set_permissions(name, Permissions::from_mode(0o600))
        .expect("restrict key permissions");
}

/// Platforms without permission bits need no restriction.
#[cfg(not(unix))]
fn restrict_to_owner(_directory: &Dir, _name: &str) {}

/// Read one request from `stream`, record it, and answer it.
fn serve(stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return Ok(());
    };
    let mut authorization = String::new();
    let mut content_length = 0_usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            match name.to_ascii_lowercase().as_str() {
                "authorization" => authorization = value.trim().to_owned(),
                "content-length" => content_length = value.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    let mut body = vec![0_u8; content_length];
    reader.read_exact(&mut body)?;
    let recorded = Recorded {
        method: method.to_owned(),
        path: path.to_owned(),
        authorization,
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    let (status, reply) = answer(&recorded, state);
    let mut stream = reader.into_inner();
    write!(
        stream,
        "HTTP/1.1 {status} Stub\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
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
        ("POST", path) if path == token_path => answer_token_exchange(request),
        ("POST", "/graphql") => answer_graphql(request, &mut state),
        ("GET", path) if runs::is_run_path(path) => answer_run(request, &mut state),
        _ => (404, json!({ "message": "Not Found" }).to_string()),
    }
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
fn answer_token_exchange(request: &Recorded) -> (u16, String) {
    if !presents_app_jwt(request) {
        return unauthorized();
    }
    let reply = json!({ "token": STUB_TOKEN, "expires_at": "2099-01-01T00:00:00Z" });
    (201, reply.to_string())
}

/// Whether `request` presents the installation token the stub issued.
fn presents_installation_token(request: &Recorded) -> bool {
    request.authorization == format!("Bearer {STUB_TOKEN}")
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
    // The last page repeats, so a test scripts only the states it cares about.
    let page = if state.pages.len() > 1 {
        state.pages.pop_front()
    } else {
        state.pages.front().cloned()
    };
    page.map_or_else(
        || (500, json!({ "message": "no page scripted" }).to_string()),
        |body| (200, body),
    )
}
