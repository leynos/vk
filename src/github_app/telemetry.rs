//! Bounded metrics and structured events for App-authenticated traffic.
//!
//! Every label is a fixed class: no path, repository, token, or raw error
//! reaches a metric. Metric names retain their historical `vk.watch.*` prefix
//! so existing dashboards and recorded samples keep working. The library
//! installs no recorder; the application's, if any, collects them.

use std::time::Instant;

#[cfg(test)]
pub(crate) use crate::cli_common::metrics::recorded;
use metrics::{counter, histogram};

use crate::api::status_class;

/// Requests sent, by family, outcome, and status class.
const REQUEST_COUNT: &str = "vk.watch.requests.total";
/// How long each request took, in seconds, with the same labels.
const REQUEST_DURATION: &str = "vk.watch.request.duration.seconds";
/// Requests the shared budget held back, by reason.
const DEFERRAL_COUNT: &str = "vk.watch.requests.deferred.total";
/// Responses that asked the client to stay away, by family.
const RATE_LIMITED_COUNT: &str = "vk.watch.requests.rate_limited.total";
/// Pauses while another request held the shared allowance.
const BUSY_WAIT_COUNT: &str = "vk.watch.budget.busy_waits.total";
/// Cooldowns GitHub asked for, by whether the ledger kept them.
const COOLDOWN_COUNT: &str = "vk.watch.budget.cooldowns.total";

/// One request in flight. It is recorded when it ends, or as
/// `cancelled` if it is dropped first, and never twice.
pub(crate) struct RequestRecord {
    /// `rest`, `graphql`, or `stream`.
    family: &'static str,
    /// When the request was sent.
    started: Instant,
    /// Whether the request's end has been recorded.
    is_recorded: bool,
}

impl RequestRecord {
    /// Start timing a request of `family`.
    pub(crate) fn start(family: &'static str) -> Self {
        Self {
            family,
            started: Instant::now(),
            is_recorded: false,
        }
    }

    /// Record how the request ended: `outcome`, and the status of a
    /// response, if one arrived.
    pub(crate) fn finish(mut self, outcome: &'static str, status: Option<u16>) {
        self.record(outcome, status.map_or("none", status_class));
    }

    /// Count and time the request once.
    fn record(&mut self, outcome: &'static str, class: &'static str) {
        self.is_recorded = true;
        let family = self.family;
        let labels = [
            ("family", family),
            ("outcome", outcome),
            ("status_class", class),
        ];
        counter!(REQUEST_COUNT, &labels).increment(1);
        histogram!(REQUEST_DURATION, &labels).record(self.started.elapsed().as_secs_f64());
        tracing::debug!(family, outcome, status_class = class, "request finished");
    }
}

impl Drop for RequestRecord {
    fn drop(&mut self) {
        if !self.is_recorded {
            self.record("cancelled", "none");
        }
    }
}

/// Count a request the shared budget held back for `reason`.
pub(crate) fn record_deferral(reason: &'static str) {
    counter!(DEFERRAL_COUNT, "reason" => reason).increment(1);
    tracing::debug!(reason, "request deferred by the shared budget");
}

/// Count a response of `family` that asked the client to stay away.
pub(crate) fn record_rate_limited(family: &'static str) {
    counter!(RATE_LIMITED_COUNT, "family" => family).increment(1);
    tracing::debug!(family, "GitHub asked the client to stay away");
}

/// Count one pause, the `attempt`th, while the allowance was busy.
pub(crate) fn record_busy_wait(attempt: u32) {
    counter!(BUSY_WAIT_COUNT).increment(1);
    tracing::debug!(attempt, "shared allowance busy; waiting");
}

/// Count a cooldown and whether the ledger recorded it.
pub(crate) fn record_cooldown(is_recorded: bool) {
    let outcome = if is_recorded {
        "recorded"
    } else {
        "ledger_unavailable"
    };
    counter!(COOLDOWN_COUNT, "outcome" => outcome).increment(1);
    tracing::debug!(outcome, "cooldown settled with the shared ledger");
}
