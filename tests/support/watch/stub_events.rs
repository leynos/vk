//! Event subscriptions and streams the GitHub stand-in can be scripted with.
//!
//! Unscripted, the stub answers as GitHub does for an account outside the
//! Event Streams preview. A test enrols the account and scripts the first
//! stream: when it sends an event and when it hangs up, each counted in
//! checks reads the stub has received, so that a test needs no sleeps.

use std::collections::VecDeque;
use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{Recorded, State, lock, presents_installation_token};

/// Path prefix of every subscription request.
pub const SUBSCRIPTIONS: &str = "/event-subscriptions";
/// Path of the one stream the stub serves.
const STREAM_PATH: &str = "/event-subscriptions/sub_stub/events";
/// Pause between heartbeats; far inside the client's idle timeout.
const HEARTBEAT_EVERY: Duration = Duration::from_millis(200);
/// An event worth reading the pull request for.
const EVENT: &[u8] = b"event: com.github.pull_request.check_suite.status.changed.v1\ndata: {}\n\n";
/// Pause between looks at the script.
const TICK: Duration = Duration::from_millis(5);

/// One thing a scripted stream does, once the stub has received at least
/// the given number of checks reads.
#[derive(Debug, Clone, Copy)]
pub enum StreamStep {
    /// Send an event.
    EventAfterReads(usize),
    /// Hang up.
    CloseAfterReads(usize),
}

/// Scripted subscriptions and streams.
#[derive(Default)]
pub struct EventScript {
    /// Whether the account is enrolled in the preview.
    is_enabled: bool,
    /// Whether a request for the stream is answered with a JSON document.
    is_stream_json: bool,
    /// What the next stream attached does before it idles.
    steps: VecDeque<StreamStep>,
    /// Optional release signal for that stream's scripted close step.
    close_gate: Option<Arc<AtomicBool>>,
    /// Streams being served.
    workers: Vec<JoinHandle<()>>,
}

/// Steps and release gate owned by one attached stream worker.
struct ActiveStream {
    steps: VecDeque<StreamStep>,
    close_gate: Option<Arc<AtomicBool>>,
}

impl EventScript {
    /// Enrol the account and script the first stream attached.
    pub fn enable(&mut self, steps: &[StreamStep], close_gate: Option<Arc<AtomicBool>>) {
        self.is_enabled = true;
        self.steps = steps.iter().copied().collect();
        self.close_gate = close_gate;
    }

    /// Enrol the account, but answer a request for the stream with a JSON
    /// document, as a server that does not speak the protocol would.
    pub const fn enable_without_streams(&mut self) {
        self.is_enabled = true;
        self.is_stream_json = true;
    }

    /// Take the threads serving streams, to wait for them to finish.
    pub fn take_workers(&mut self) -> Vec<JoinHandle<()>> {
        std::mem::take(&mut self.workers)
    }

    /// Answer a subscription request that is not a stream being opened.
    pub fn answer(&self, request: &Recorded) -> (u16, String) {
        if !self.is_enabled {
            let body = json!({
                "message": "Event subscriptions are not enabled for this account.",
                "errors": [{ "resource": "EventSubscription", "code": "not_enabled" }]
            });
            return (403, body.to_string());
        }
        if (request.method.as_str(), request.path.as_str()) == ("GET", STREAM_PATH) {
            return (200, json!({ "events": [] }).to_string());
        }
        if (request.method.as_str(), request.path.as_str()) != ("POST", SUBSCRIPTIONS) {
            return (404, json!({ "message": "Not Found" }).to_string());
        }
        // A real reply names where the events are; a client must not use it.
        let body = json!({ "id": "sub_stub", "events_url": "http://192.0.2.1/elsewhere" });
        (201, body.to_string())
    }
}

/// Whether `request` opens the stream of an enrolled account, with the
/// installation token. Anything else gets an ordinary reply.
pub fn opens_stream(request: &Recorded, state: &Mutex<State>) -> bool {
    let is_stream = (request.method.as_str(), request.path.as_str()) == ("GET", STREAM_PATH);
    let events = &lock(state).events;
    is_stream && presents_installation_token(request) && events.is_enabled && !events.is_stream_json
}

/// Record the request and serve the stream on a thread of its own, so that
/// the stub goes on answering reads while the stream is open.
pub fn serve_stream(
    mut stream: TcpStream,
    request: Recorded,
    state: &Arc<Mutex<State>>,
    is_stopping: Arc<AtomicBool>,
) -> std::io::Result<()> {
    stream.write_all(
        concat!(
            "HTTP/1.1 200 OK\r\n",
            "content-type: text/event-stream\r\n",
            "cache-control: no-cache\r\n",
            "connection: close\r\n\r\n",
        )
        .as_bytes(),
    )?;
    stream.flush()?;
    let script = {
        let mut locked = lock(state);
        locked.requests.push(request);
        ActiveStream {
            steps: std::mem::take(&mut locked.events.steps),
            close_gate: locked.events.close_gate.take(),
        }
    };
    let worker = {
        let state = Arc::clone(state);
        std::thread::spawn(move || {
            // A client that hangs up ends its own stream and nothing else.
            let _ignored = run_stream(stream, script, &state, &is_stopping);
        })
    };
    lock(state).events.workers.push(worker);
    Ok(())
}

/// Number of checks reads the stub has received.
fn checks_reads(state: &Mutex<State>) -> usize {
    lock(state)
        .requests
        .iter()
        .filter(|request| request.path == "/graphql")
        .count()
}

/// Take the step at the front of `steps` if `reads` makes it due.
fn take_due(script: &mut ActiveStream, reads: usize) -> Option<StreamStep> {
    let is_due = match script.steps.front()? {
        StreamStep::EventAfterReads(due) => reads >= *due,
        StreamStep::CloseAfterReads(due) => {
            reads >= *due
                && script
                    .close_gate
                    .as_ref()
                    .is_none_or(|gate| gate.load(Ordering::SeqCst))
        }
    };
    if is_due {
        script.steps.pop_front()
    } else {
        None
    }
}

/// Send a heartbeat when one is due.
fn beat(stream: &mut TcpStream, last: &mut Option<Instant>) -> std::io::Result<()> {
    if last.is_some_and(|sent| sent.elapsed() < HEARTBEAT_EVERY) {
        return Ok(());
    }
    *last = Some(Instant::now());
    stream.write_all(b": heartbeat\n\n")?;
    stream.flush()
}

/// Follow `steps`, then idle on heartbeats until the stub stops or the
/// client hangs up.
fn run_stream(
    mut stream: TcpStream,
    mut script: ActiveStream,
    state: &Mutex<State>,
    is_stopping: &AtomicBool,
) -> std::io::Result<()> {
    let mut last_heartbeat = None;
    while !is_stopping.load(Ordering::SeqCst) {
        match take_due(&mut script, checks_reads(state)) {
            Some(StreamStep::CloseAfterReads(_)) => return Ok(()),
            Some(StreamStep::EventAfterReads(_)) => {
                stream.write_all(EVENT)?;
                stream.flush()?;
            }
            None => {}
        }
        beat(&mut stream, &mut last_heartbeat)?;
        std::thread::sleep(TICK);
    }
    Ok(())
}
