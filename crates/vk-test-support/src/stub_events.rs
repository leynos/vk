//! Event subscriptions and streams the GitHub stand-in can be scripted with.
//!
//! Unscripted, the stub answers as GitHub does for an account outside the
//! Event Streams preview. A test enrols the account and scripts the first
//! stream: when it sends an event and when it hangs up, each counted in
//! checks reads the stub has received, so that a test needs no sleeps.

use http_body_util::{BodyExt, StreamBody};
use hyper::{
    Response,
    body::{Bytes, Frame},
};
use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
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
    /// Optional test-owned release signal for the scripted disconnect.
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

/// Feed the connection until the script closes it or the reader leaves.
pub fn serve_stream(request: Recorded, state: Arc<Mutex<State>>) -> super::Reply {
    let (steps, close_gate) = {
        let mut locked = lock(&state);
        locked.requests.push(request);
        (
            std::mem::take(&mut locked.events.steps),
            locked.events.close_gate.take(),
        )
    };
    let frames = futures::stream::unfold(
        (steps, state, None, close_gate),
        |(mut steps, state, mut last, close_gate)| async move {
            loop {
                let data = match take_due(&mut steps, checks_reads(&state), close_gate.as_deref()) {
                    Some(StreamStep::CloseAfterReads(_)) => return None,
                    Some(StreamStep::EventAfterReads(_)) => EVENT,
                    None if last.is_none_or(|sent: Instant| sent.elapsed() >= HEARTBEAT_EVERY) => {
                        last = Some(Instant::now());
                        b": heartbeat\n\n"
                    }
                    None => {
                        tokio::time::sleep(TICK).await;
                        continue;
                    }
                };
                return Some((
                    Ok(Frame::data(Bytes::from_static(data))),
                    (steps, state, last, close_gate),
                ));
            }
        },
    );
    let mut response = Response::new(StreamBody::new(frames).boxed_unsync());
    response.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("text/event-stream"),
    );
    response.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-cache"),
    );
    response.headers_mut().insert(
        hyper::header::CONNECTION,
        hyper::header::HeaderValue::from_static("close"),
    );
    response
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
fn take_due(
    steps: &mut VecDeque<StreamStep>,
    reads: usize,
    close_gate: Option<&AtomicBool>,
) -> Option<StreamStep> {
    let is_due = match steps.front()? {
        StreamStep::EventAfterReads(due) => reads >= *due,
        StreamStep::CloseAfterReads(due) => {
            reads >= *due && close_gate.is_none_or(|gate| gate.load(Ordering::SeqCst))
        }
    };
    if is_due { steps.pop_front() } else { None }
}
