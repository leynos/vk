//! Deliver bounded reply output without changing the remote write classification.

use super::{Cancel, Failure, ReplyResult, diagnostic, telemetry};
use std::io::{self, Write};
use tokio::time::Instant;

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
            Err(error) => error.failure.author_is_reply_author,
        };
        let status = match result {
            Ok(result) => self.deliver(result).await,
            Err(error) => {
                write_diagnostic(self.json, &error.diagnostic(run_id), &self.streams.error)
            }
        };
        if !self.json {
            telemetry::finish(trace, same_author, self).await;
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
    let mut failure = Failure::new("failed", "output_failed");
    failure.tracking_id = Some(result.tracking.id);
    if let Some(reply) = result.reply {
        failure.write_state = "posted";
        failure.reply_url = Some(reply.url);
    }
    failure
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
    writeln!(out, "Tracking-ID: {}", result.tracking.id)
}

/// An unavailable stderr must never change the write classification.
pub(super) fn report(json: bool, error: &Failure, sink: &super::Sink) -> u8 {
    write_diagnostic(json, &diagnostic::Diagnostic::from(error), sink)
}

/// Use the same framing for startup, runtime and delivery failures.
fn write_diagnostic(json: bool, error: &diagnostic::Diagnostic<'_>, sink: &super::Sink) -> u8 {
    telemetry::diagnose(render_diagnostic(json, error), sink.clone());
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
