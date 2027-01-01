//! Collect opt-in reply telemetry without blocking the command on stderr.

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use metrics_util::debugging::{DebugValue, DebuggingRecorder, Snapshotter};
use ortho_config::EnvSource;
use tracing_subscriber::fmt::format::FmtSpan;

/// Hard cap on retained human trace bytes for a single invocation.
const TRACE_LIMIT: usize = 16 * 1024;

/// The binary runs one command. Only the opt-in human path owns a recorder.
pub(super) struct Trace {
    /// Storage shared with the subscriber until delivery.
    buffer: Buffer,
    /// Read-only access to the per-process recorder.
    metrics: Snapshotter,
}

/// For example, JSON mode leaves both global subscribers untouched.
pub(super) fn start(
    json: bool,
    env: &impl EnvSource,
    install: impl FnOnce() -> Option<Trace>,
) -> Option<Trace> {
    if json || env.get("VK_REPLY_TRACE").is_none_or(|value| value != "1") {
        return None;
    }
    install()
}

/// Install the process-global subscriber and recorder once, exclusively from
/// the binary composition root. Tests use local recorders or inject a fake.
pub(super) fn install() -> Option<Trace> {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_env_filter("vk::reply=info")
        .with_span_events(FmtSpan::CLOSE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .try_init()
        .ok()?;
    let recorder = DebuggingRecorder::new();
    let metrics = recorder.snapshotter();
    recorder.install().ok()?;
    Some(Trace { buffer, metrics })
}

impl Trace {
    /// Include final measurements before returning the invocation's trace.
    pub(super) fn append_to(self, bytes: &mut Vec<u8>) {
        emit_metrics(&self.metrics);
        if let Ok(mut buffer) = self.buffer.0.lock() {
            bytes.append(&mut *buffer);
        }
    }
}

/// Forward only known reply measurements and closed stage labels.
fn emit_metrics(metrics: &Snapshotter) {
    for (key, _, _, value) in metrics.snapshot().into_vec() {
        match (key.key().name(), value) {
            ("vk_reply_attempts_total", DebugValue::Counter(count)) => {
                tracing::info!(vk_reply_attempts_total = count, "reply metrics");
            }
            ("vk_reply_stage_duration_seconds", DebugValue::Histogram(samples)) => {
                let stage = key
                    .key()
                    .labels()
                    .find(|label| label.key() == "stage")
                    .map(metrics::Label::value);
                for sample in samples {
                    tracing::info!(
                        stage,
                        vk_reply_stage_duration_seconds = sample.0,
                        "reply metrics"
                    );
                }
            }
            _ => {}
        }
    }
}

/// A stalled peer must never delay a POST or its verification.
#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Ok(mut buffer) = self.0.lock() {
            let available = TRACE_LIMIT.saturating_sub(buffer.len());
            buffer.extend(bytes.iter().take(available));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Keep uncertain writes separate from known acceptances and refusals.
pub(super) fn record_attempt(
    kind: super::CommentKind,
    result: &Result<crate::reply::service::Completion, super::Failure>,
) {
    let recovery = match result {
        Ok(reply) => reply.reconciliation,
        Err(error) => error.reconciliation,
    };
    if let Some(outcome) = recovery {
        tracing::info!(
            stage = "reconciliation",
            outcome = outcome.as_str(),
            "reply reconciliation"
        );
    }
    let surface = match kind {
        super::CommentKind::Issue => "issue_comment",
        super::CommentKind::Inline => "inline_reply",
    };
    let (outcome, write_state) = classify(result);
    metrics::counter!("vk_reply_attempts_total", "surface" => surface, "outcome" => outcome)
        .increment(1);
    tracing::info!(
        surface,
        outcome,
        write_state,
        stage = "completion",
        "reply finished"
    );
}

/// Use a closed set of recovery states to keep the metric cardinality bounded.
fn classify(
    result: &Result<crate::reply::service::Completion, super::Failure>,
) -> (&'static str, &'static str) {
    match result {
        Ok(completion) if completion.deduplicated => ("deduplicated", "not_posted"),
        Ok(completion) if completion.preview.is_some() => ("preview", "not_posted"),
        Ok(_) => ("posted", "posted"),
        Err(error) if error.class == crate::reply::outcome::FailureClass::OutcomeUnverified => {
            let outcome = match error.write_state {
                crate::reply::outcome::WriteState::Posted => "unverified_posted",
                crate::reply::outcome::WriteState::Unknown => "unverified_unknown",
                crate::reply::outcome::WriteState::NotPosted => "unverified_not_posted",
            };
            (outcome, error.write_state.as_str())
        }
        Err(error) => (error.class.as_str(), error.write_state.as_str()),
    }
}

#[cfg(test)]
mod tests {
    //! Classification preserves the remote write state independently of recording.
    use super::*;
    #[rstest::rstest]
    #[case(crate::reply::outcome::WriteState::Posted, "unverified_posted")]
    #[case(crate::reply::outcome::WriteState::Unknown, "unverified_unknown")]
    #[case(crate::reply::outcome::WriteState::NotPosted, "unverified_not_posted")]
    fn uncertain_outcome_labels(
        #[case] state: crate::reply::outcome::WriteState,
        #[case] label: &str,
    ) {
        let error = crate::reply::Failure::unverified("test_failure", state);
        assert_eq!(
            classify(&Err(error)),
            (label, state.as_str()),
            "wrong recovery class"
        );
    }
}
