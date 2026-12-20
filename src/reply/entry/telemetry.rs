//! Collect opt-in reply telemetry without blocking the command on stderr.

use std::io::{self, Write};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use metrics_util::debugging::{DebugValue, DebuggingRecorder, Snapshotter};
use ortho_config::EnvSource;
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

/// Install the binary's opt-in trace collector once from the composition root.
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

/// Optional output follows the result. A full stderr must never turn a
/// delivered preview into an output failure or delay an interrupted command.
pub(super) async fn finish(
    trace: Option<Trace>,
    same_author: bool,
    delivery: &super::Delivery<'_>,
) {
    let mut bytes = Vec::new();
    if same_author {
        bytes.extend_from_slice(
            b"Warning: the posting account also wrote the target comment. Check the reference.\n",
        );
    }
    if let Some(trace) = trace {
        emit_metrics(&trace.metrics);
        if let Ok(mut buffer) = trace.buffer.0.lock() {
            bytes.append(&mut *buffer);
        }
    }
    if bytes.is_empty() {
        return;
    }
    let Some(deadline) = delivery.deadline(Some(STDERR_GRACE)) else {
        return;
    };
    tokio::select! {
        biased;
        () = delivery.cancel.clone() => {}
        () = tokio::time::sleep_until(deadline) => {}
        () = write_optional(bytes, delivery.streams.error.clone()) => {}
    }
}

/// Detached OS threads release stalled descriptors when the command exits.
async fn write_optional(bytes: Vec<u8>, sink: super::Sink) {
    let (done, receiver) = tokio::sync::oneshot::channel();
    write_stderr(bytes, sink, move || {
        let _ = done.send(());
    });
    let _ = receiver.await;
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
pub(super) fn diagnose(bytes: Vec<u8>, sink: super::Sink) {
    let (done, receiver) = mpsc::sync_channel(1);
    write_stderr(bytes, sink, move || {
        let _ = done.send(());
    });
    let _ = receiver.recv_timeout(STDERR_GRACE);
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
        tracing::info!(stage = "reconciliation", outcome, "reply reconciliation");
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

/// If thread creation fails, dropping the completion sender releases the receiver.
fn write_stderr(bytes: Vec<u8>, sink: super::Sink, complete: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().spawn(move || {
        let _ = sink(&bytes);
        complete();
    });
}

/// Use a closed set of recovery states to keep the metric cardinality bounded.
fn classify(
    result: &Result<crate::reply::service::Completion, super::Failure>,
) -> (&'static str, &'static str) {
    match result {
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
    }
}
