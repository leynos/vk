//! Rate-limit behaviour the GitHub stand-in can be scripted with.
//!
//! Unscripted, the stub sends no rate-limit headers at all, as a server that
//! does not meter requests would. A test scripts a GraphQL allowance, which
//! each reply then counts down as GitHub does, or scripts that the next
//! GraphQL request is refused with a `retry-after`. It can also be told to
//! hold GraphQL requests unanswered, so that a test can act while one is in
//! flight; a held request is answered only when the stub stops.

use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

use super::{Recorded, State, lock, reply};

/// Allowance the stub claims to grant per window.
const LIMIT: u32 = 5000;
/// Seconds until the window the stub reports resets.
const WINDOW_SECONDS: u64 = 3600;

/// Scripted rate-limit behaviour.
#[derive(Default)]
pub struct Quota {
    /// GraphQL allowance left, when scripted; each reply spends one point.
    graphql_remaining: Option<u32>,
    /// When the metered window resets, in seconds since the Unix epoch.
    resets_at: u64,
    /// Seconds the next GraphQL request is told to wait, when scripted.
    retry_after: Option<u32>,
    /// Header lines owed to the reply being written.
    owed_headers: String,
    /// Whether GraphQL requests are left unanswered for now.
    is_holding: bool,
    /// GraphQL requests received and not yet answered.
    in_flight: usize,
    /// Threads that answer the held requests once they are released.
    workers: Vec<JoinHandle<()>>,
}

/// Whether `request` is a GraphQL request the stub is holding back.
pub fn is_held(request: &Recorded, state: &Mutex<State>) -> bool {
    request.path == "/graphql" && lock(state).quota.is_holding
}

/// Leave `request` in flight until the stub stops, so that its connection
/// stays open. The accept loop goes on serving other clients meanwhile.
pub fn park(
    stream: TcpStream,
    request: Recorded,
    state: &Arc<Mutex<State>>,
    is_stopping: &Arc<AtomicBool>,
) {
    let (shared, stopping) = (Arc::clone(state), Arc::clone(is_stopping));
    lock(state).quota.in_flight += 1;
    let worker = std::thread::spawn(move || {
        while !stopping.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        // The client has usually gone by now; an answer it cannot receive
        // is no failure of the stub.
        drop(reply(stream, &request, &shared));
    });
    lock(state).quota.workers.push(worker);
}

impl Quota {
    /// Leave GraphQL requests unanswered from now on.
    pub const fn hold_graphql(&mut self) {
        self.is_holding = true;
    }

    /// GraphQL requests received and not yet answered.
    pub const fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Take the threads answering held requests, to join them.
    pub fn take_workers(&mut self) -> Vec<JoinHandle<()>> {
        std::mem::take(&mut self.workers)
    }

    /// Meter GraphQL requests against an allowance of `points`.
    pub fn grant_graphql(&mut self, points: u32) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        self.graphql_remaining = Some(points);
        // One window for the whole test, as GitHub keeps one for an hour.
        self.resets_at = now + WINDOW_SECONDS;
    }

    /// Refuse the next GraphQL request, asking for a wait of `seconds`.
    pub const fn limit_next_graphql(&mut self, seconds: u32) {
        self.retry_after = Some(seconds);
    }

    /// The refusal owed to a GraphQL request, if one is scripted.
    pub fn refusal(&mut self) -> Option<(u16, String)> {
        let seconds = self.retry_after.take()?;
        self.owed_headers = format!("retry-after: {seconds}\r\n");
        let body = json!({ "message": "You have exceeded a secondary rate limit." });
        Some((429, body.to_string()))
    }

    /// Spend one point and note the headers the GraphQL reply carries.
    pub fn meter_graphql(&mut self) {
        let Some(remaining) = self
            .graphql_remaining
            .map(|points| points.saturating_sub(1))
        else {
            return;
        };
        self.graphql_remaining = Some(remaining);
        self.owed_headers = format!(
            concat!(
                "x-ratelimit-limit: {}\r\n",
                "x-ratelimit-remaining: {}\r\n",
                "x-ratelimit-reset: {}\r\n",
            ),
            LIMIT, remaining, self.resets_at
        );
    }

    /// Take the header lines owed to the reply being written.
    pub fn take_headers(&mut self) -> String {
        std::mem::take(&mut self.owed_headers)
    }
}
