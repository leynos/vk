//! Stand-alone CI observation for the `watch` sub-command.
//!
//! `vk watch` observes continuous-integration evidence for one pull request
//! revision and reports a verdict with a documented exit code. The design
//! lives in `docs/vk-watch-design.md`. Policy is kept apart from adapters:
//! the modules that validate input, classify outcomes, and build documents
//! are pure, and only [`run`] composes them with the process's streams.

mod api;
mod auth;
mod budget;
mod clock;
pub(crate) mod diagnostic;
pub(crate) mod duration;
pub(crate) mod early_mode;
mod entry;
mod host_config;
mod http;
mod observe;
mod outcome;
pub(crate) mod output;
pub(crate) mod plan;
mod policy;
mod reducer;
pub(crate) mod sanitize;
mod session;
mod snapshot;
mod stream;
pub(crate) mod target;
mod verdict;

pub(crate) mod telemetry {
    //! Bounded metrics and structured events for watch traffic.
    //!
    //! Every label is a fixed class: no path, repository, token, or raw
    //! error reaches a metric. The library installs no recorder; the
    //! application's, if any, collects them.

    use std::time::Instant;

    use metrics::{counter, histogram};
    #[cfg(test)]
    use metrics_util::debugging::{DebugValue, DebuggingRecorder};

    use super::reducer::{StreamLoss, StreamSignal};
    use crate::api::status_class;

    /// Requests sent, by family, outcome, and status class.
    const REQUEST_COUNT: &str = "vk.watch.requests.total";
    /// How long each request took, in seconds, with the same labels.
    const REQUEST_DURATION: &str = "vk.watch.request.duration.seconds";
    /// Requests the shared budget held back, by reason.
    const DEFERRAL_COUNT: &str = "vk.watch.requests.deferred.total";
    /// Responses that asked the watch to stay away, by family.
    const RATE_LIMITED_COUNT: &str = "vk.watch.requests.rate_limited.total";
    /// Event-stream signals the observation heard, by signal and reason.
    const STREAM_SIGNAL_COUNT: &str = "vk.watch.stream.signals.total";
    /// Pauses while another request held the shared allowance.
    const BUSY_WAIT_COUNT: &str = "vk.watch.budget.busy_waits.total";
    /// Cooldowns GitHub asked for, by whether the ledger kept them.
    const COOLDOWN_COUNT: &str = "vk.watch.budget.cooldowns.total";
    /// Falls back to polling after the event stream was given up, by reason.
    const STREAM_FALLBACK_COUNT: &str = "vk.watch.stream.fallbacks.total";
    /// Installation-token renewals, by outcome.
    const TOKEN_RENEWAL_COUNT: &str = "vk.watch.token.renewals.total";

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

    /// Count a response of `family` that asked the watch to stay away.
    pub(crate) fn record_rate_limited(family: &'static str) {
        counter!(RATE_LIMITED_COUNT, "family" => family).increment(1);
        tracing::debug!(family, "GitHub asked the watch to stay away");
    }

    /// Count one event-stream signal.
    pub(crate) fn record_stream_signal(signal: StreamSignal) {
        let (kind, reason) = match signal {
            StreamSignal::Attached => ("attached", "none"),
            StreamSignal::Detached(loss) => ("detached", loss.as_str()),
            StreamSignal::Unavailable(loss) => ("unavailable", loss.as_str()),
            StreamSignal::Hint => ("hint", "none"),
        };
        counter!(STREAM_SIGNAL_COUNT, "signal" => kind, "reason" => reason).increment(1);
        tracing::debug!(signal = kind, reason, "event stream signal");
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

    /// Count a fall back to polling after `loss`, `attachments` attachments in.
    pub(crate) fn record_stream_fallback(loss: StreamLoss, attachments: u32) {
        counter!(STREAM_FALLBACK_COUNT, "reason" => loss.as_str()).increment(1);
        tracing::debug!(
            reason = loss.as_str(),
            attachments,
            "event stream given up; polling"
        );
    }

    /// Count an installation-token renewal that ended in `outcome`.
    pub(crate) fn record_token_renewal(outcome: &'static str) {
        counter!(TOKEN_RENEWAL_COUNT, "outcome" => outcome).increment(1);
        tracing::debug!(outcome, "installation token renewal");
    }

    /// Test support: the labels of every series named `name` that `run`
    /// records, with a counter's value or a histogram's number of samples,
    /// captured by a recorder local to the test.
    #[cfg(test)]
    pub(crate) async fn recorded<F: Future>(
        name: &str,
        run: impl FnOnce() -> F,
    ) -> Vec<(Vec<String>, u64)> {
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        {
            let _recording = metrics::set_default_local_recorder(&recorder);
            run().await;
        }
        let counted = snapshotter.snapshot().into_vec().into_iter();
        counted
            .filter_map(|(key, _, _, value)| match value {
                _ if key.key().name() != name => None,
                DebugValue::Counter(count) => Some((labels_of(&key), count)),
                DebugValue::Histogram(samples) => Some((
                    labels_of(&key),
                    u64::try_from(samples.len()).unwrap_or(u64::MAX),
                )),
                DebugValue::Gauge(_) => None,
            })
            .collect()
    }

    /// Test support: `key`'s labels as `name=value` strings.
    #[cfg(test)]
    fn labels_of(key: &metrics_util::CompositeKey) -> Vec<String> {
        key.key()
            .labels()
            .map(|label| format!("{}={}", label.key(), label.value()))
            .collect()
    }
}

pub(crate) use entry::{
    Invocation, Streams, cancellation, parse_failure_exit, run, startup_failure_exit,
};
