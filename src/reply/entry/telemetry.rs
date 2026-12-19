//! Collect opt-in reply telemetry without blocking the command on stderr.

use std::io::{self, Write};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use metrics_util::debugging::{DebugValue, DebuggingRecorder, Snapshotter};
use ortho_config::EnvSource;
use tokio::time::Instant;
use tracing_subscriber::fmt::format::FmtSpan;

/// Maximum wait for a final stderr write, even after an invocation timeout.
const STDERR_GRACE: Duration = Duration::from_millis(100);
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
pub(super) fn start(json: bool, env: &impl EnvSource) -> Option<Trace> {
    if json || env.get("VK_REPLY_TRACE").is_none_or(|value| value != "1") {
        return None;
    }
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
    /// For example, omit optional timing data if delivery used the whole budget.
    pub(super) fn finish(self, limit: Instant) {
        emit_metrics(&self.metrics);
        if let Ok(mut bytes) = self.buffer.0.lock() {
            let data = std::mem::take(&mut *bytes);
            drop(bytes);
            send(
                data,
                limit
                    .saturating_duration_since(Instant::now())
                    .min(STDERR_GRACE),
            );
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

/// Give even a timeout diagnostic one short chance to reach the caller.
pub(super) fn diagnose(bytes: Vec<u8>) {
    send(bytes, STDERR_GRACE);
}

/// The OS releases a blocked descriptor on exit. A runtime-owned worker
/// would instead force shutdown to wait indefinitely for the reader.
fn send(bytes: Vec<u8>, budget: Duration) {
    if budget.is_zero() || bytes.is_empty() {
        return;
    }
    let (done, receiver) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new().spawn(move || {
        let _ = io::stderr().lock().write_all(&bytes);
        let _ = done.send(());
    });
    if worker.is_ok() {
        let _ = receiver.recv_timeout(budget);
    }
}

/// Give the caller a chance to spot a mistaken reference without revealing identities.
pub(super) fn warn_same_author() {
    diagnose(
        b"Warning: the posting account also wrote the target comment. Check the reference.\n"
            .to_vec(),
    );
}

/// Keep uncertain writes separate from known acceptances and refusals.
pub(super) fn record_attempt(
    kind: super::CommentKind,
    result: &Result<crate::reply::service::Completion, super::Failure>,
) {
    let surface = match kind {
        super::CommentKind::Issue => "issue_comment",
        super::CommentKind::Inline => "inline_reply",
    };
    let (outcome, write_state) = match result {
        Ok(completion) if completion.deduplicated => ("deduplicated", "not_posted"),
        Ok(completion) if completion.preview.is_some() => ("preview", "not_posted"),
        Ok(_) => ("posted", "posted"),
        Err(error) if error.class == "outcome_unverified" => {
            let outcome = match error.write_state {
                "posted" => "unverified_posted",
                "unknown" => "unverified_unknown",
                _ => "unverified_not_posted",
            };
            (outcome, error.write_state)
        }
        Err(error) => (error.class, error.write_state),
    };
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
