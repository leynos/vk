//! Deliver bounded reply output without changing the remote write classification.

use super::{Cancel, Failure, ReplyResult, diagnostic, telemetry};
use std::io::{self, Write};
use tokio::time::Instant;

/// Keep the recovery fields outside the blocking writer. On failure the
/// command exits immediately, releasing a stalled descriptor with the process.
pub(super) async fn deliver(
    json: bool,
    result: ReplyResult,
    limit: Instant,
    cancel: &Cancel,
) -> u8 {
    let mut bytes = Vec::new();
    if render(&mut bytes, json, &result).is_err() || Instant::now() >= limit {
        return report(json, &output_failure(result));
    }
    let writer = tokio::task::spawn_blocking(move || {
        let mut out = io::stdout().lock();
        out.write_all(&bytes)?;
        out.flush()
    });
    tokio::select! {
        biased;
        () = cancel.clone() => {}
        () = tokio::time::sleep_until(limit) => {}
        written = writer => if matches!(written, Ok(Ok(()))) { return 0; },
    }
    report(json, &output_failure(result))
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
pub(super) fn report(json: bool, error: &Failure) -> u8 {
    write_diagnostic(json, &diagnostic::Diagnostic::from(error))
}

/// Use the same framing for startup, runtime and delivery failures.
pub(super) fn write_diagnostic(json: bool, error: &diagnostic::Diagnostic<'_>) -> u8 {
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
    telemetry::diagnose(out);
    error.exit_code
}
