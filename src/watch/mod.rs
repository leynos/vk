//! Stand-alone CI observation for the `watch` sub-command.
//!
//! `vk watch` observes continuous-integration evidence for one pull request
//! revision and reports a verdict with a documented exit code. The design
//! lives in `docs/vk-watch-design.md`. Policy is kept apart from adapters:
//! the modules that validate input, classify outcomes, and build documents
//! are pure, and only [`run`] composes them with the process's streams.

pub(crate) mod diagnostic;
mod entry;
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
    //! Bounded metrics and structured events for watch-specific activity.
    //!
    //! Request and budget metrics shared with the other App-authenticated
    //! commands live in [`crate::github_app::telemetry`]. Every label here is
    //! also a fixed class: no path, repository, token, or raw error reaches a
    //! metric. The library installs no recorder; the application's, if any,
    //! collects them.

    #[cfg(test)]
    pub(crate) use crate::cli_common::metrics::recorded;
    use metrics::counter;

    use super::reducer::{StreamLoss, StreamSignal};

    /// Event-stream signals the observation heard, by signal and reason.
    const STREAM_SIGNAL_COUNT: &str = "vk.watch.stream.signals.total";
    /// Falls back to polling after the event stream was given up, by reason.
    const STREAM_FALLBACK_COUNT: &str = "vk.watch.stream.fallbacks.total";
    /// Installation-token renewals, by outcome.
    const TOKEN_RENEWAL_COUNT: &str = "vk.watch.token.renewals.total";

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
}

pub(crate) use entry::{Invocation, Streams, parse_failure_exit, run, startup_failure_exit};
