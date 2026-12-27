//! Deliver bounded reply output without changing the remote write classification.

use super::{Cancel, Failure, ReplyResult, diagnostic, telemetry};
use crate::reply::outcome::{FailureClass, RecoveryContext};
use std::io::{self, Write};
use std::sync::mpsc;
use std::time::Duration;
use tokio::time::Instant;

/// Maximum wait for a final stderr write, even after an invocation timeout.
const STDERR_GRACE: Duration = Duration::from_millis(100);

/// Output policy for one invocation. Both streams share its remaining budget.
pub(super) struct Delivery<'a> {
    /// Caller-owned record sinks.
    pub(super) streams: &'a super::Streams,
    /// Emit only machine-readable records.
    pub(super) json: bool,
    /// Original invocation deadline.
    pub(super) limit: Instant,
    /// Keep the signal listener active through delivery.
    pub(super) cancel: &'a Cancel,
    /// The same monotonic source used to start the command.
    pub(super) now: fn() -> Instant,
}

impl Delivery<'_> {
    /// A stream may impose a shorter grace period within the shared budget.
    /// For example, no optional warning starts at the deadline.
    pub(super) fn deadline(&self, grace: Option<std::time::Duration>) -> Option<Instant> {
        let now = (self.now)();
        if now >= self.limit {
            return None;
        }
        Some(
            grace
                .and_then(|cap| now.checked_add(cap))
                .map_or(self.limit, |end| end.min(self.limit)),
        )
    }

    /// Deliver the result before any optional stderr work.
    /// For example, a stalled warning cannot change a successful preview.
    pub(super) async fn complete(
        &self,
        result: Result<ReplyResult, super::CommandFailure>,
        run_id: &str,
        trace: Option<telemetry::Trace>,
    ) -> u8 {
        let same_author = match &result {
            Ok(reply) => reply.target.author_is_reply_author,
            Err(error) => error.failure.context.author_is_reply_author,
        };
        let status = match result {
            Ok(result) => self.deliver(result).await,
            Err(error) => {
                write_diagnostic(self.json, &error.diagnostic(run_id), &self.streams.error)
            }
        };
        if !self.json {
            finish(trace, same_author, self).await;
        }
        status
    }

    /// Keep recovery information outside the potentially blocked writer.
    async fn deliver(&self, result: ReplyResult) -> u8 {
        let Self {
            json,
            limit,
            cancel,
            ..
        } = *self;
        let mut bytes = Vec::new();
        if render(&mut bytes, json, &result).is_err() || self.deadline(None).is_none() {
            return report(json, &output_failure(result), &self.streams.error);
        }
        let output = self.streams.output.clone();
        let writer = tokio::task::spawn_blocking(move || output(&bytes));
        tokio::select! {
            biased;
            () = cancel.clone() => {}
            () = tokio::time::sleep_until(limit) => {}
            written = writer => if matches!(written, Ok(Ok(()))) { return 0; },
        }
        report(json, &output_failure(result), &self.streams.error)
    }
}

/// A broken output stream cannot undo a verified remote write. Keep its
/// recovery information separate from potentially sensitive I/O error text.
fn output_failure(result: ReplyResult) -> Failure {
    let mut failure = Failure::new(FailureClass::Failed, "output_failed");

    if result.reply.is_some() {
        failure.mark_posted();
    }
    failure.with_context(RecoveryContext {
        reply_url: result.reply.map(|reply| reply.url),
        tracking_id: Some(result.tracking.id),
        author_is_reply_author: result.target.author_is_reply_author,
    })
}

/// Render the only stdout record. A hidden marker still needs a recovery ID.
fn render(out: &mut impl Write, json: bool, result: &ReplyResult) -> io::Result<()> {
    if json {
        serde_json::to_writer(&mut *out, result)?;
        return writeln!(out);
    }
    if let Some(message) = &result.message {
        writeln!(
            out,
            "{} {}\n---\n{message}\n---",
            result.target.kind, result.target.url
        )?;
    } else if let Some(reply) = &result.reply {
        writeln!(out, "{}", reply.url)?;
    }
    if let Some(login) = &result.posting_login {
        writeln!(out, "Posting as: @{login}")?;
    }
    writeln!(out, "Tracking-ID: {}", result.tracking.id)
}

/// An unavailable stderr must never change the write classification.
pub(super) fn report(json: bool, error: &Failure, sink: &super::Sink) -> u8 {
    write_diagnostic(json, &diagnostic::Diagnostic::from(error), sink)
}

/// Use the same framing for startup, runtime and delivery failures.
fn write_diagnostic(json: bool, error: &diagnostic::Diagnostic<'_>, sink: &super::Sink) -> u8 {
    diagnose(render_diagnostic(json, error), sink.clone());
    error.exit_code
}

/// Render one complete diagnostic before handing off to the bounded sink.
fn render_diagnostic(json: bool, error: &diagnostic::Diagnostic<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    if json {
        let _ = serde_json::to_writer(&mut out, error);
        let _ = writeln!(out);
    } else {
        let _ = writeln!(out, "Error: {} ({})", error.message, error.write_state);
        if let Some(id) = error.run_id {
            let _ = writeln!(out, "Run-ID: {id}");
        }
        if let Some(delay) = error.retry_after_seconds {
            let _ = writeln!(out, "Retry after {delay} seconds.");
        }
        if let Some(id) = &error.tracking_id {
            let _ = writeln!(out, "Tracking-ID: {id}");
        }
        if let Some(url) = &error.reply_url {
            let _ = writeln!(out, "{url}");
        }
    }
    out
}

/// Optional output follows the result. A full stderr must never turn a
/// delivered preview into an output failure or delay an interrupted command.
async fn finish(trace: Option<telemetry::Trace>, same_author: bool, delivery: &Delivery<'_>) {
    let mut bytes = Vec::new();
    if same_author {
        bytes.extend_from_slice(
            b"Warning: the posting account also wrote the target comment. Check the reference.\n",
        );
    }
    if let Some(trace) = trace {
        trace.append_to(&mut bytes);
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

/// Give even a timeout diagnostic one short chance to reach the caller.
fn diagnose(bytes: Vec<u8>, sink: super::Sink) {
    let (done, receiver) = mpsc::sync_channel(1);
    write_stderr(bytes, sink, move || {
        let _ = done.send(());
    });
    let _ = receiver.recv_timeout(STDERR_GRACE);
}

/// If thread creation fails, dropping the completion sender releases the receiver.
fn write_stderr(bytes: Vec<u8>, sink: super::Sink, complete: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().spawn(move || {
        let _ = sink(&bytes);
        complete();
    });
}
