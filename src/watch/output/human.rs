//! The human transcript: progress lines and a final summary.
//!
//! Output is append-only so that it stays useful when captured to a file.
//! Symbols and colour repeat what the words already say, and every name that
//! came from GitHub is sanitized before display.

use std::io::{self, Write};

use chrono::{DateTime, Utc};

use super::result::display_order;
use crate::watch::observe::ProgressSink;
use crate::watch::reducer::{Blocking, Progress, Verdict};
use crate::watch::sanitize::for_display;
use crate::watch::snapshot::{CheckRecord, CheckState, Counts, Snapshot};

/// Characters of a commit SHA shown to a person.
const SHORT_SHA_LENGTH: usize = 12;

/// Whether to decorate text with ANSI colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Style {
    /// Emit ANSI colour sequences.
    pub(crate) is_coloured: bool,
}

impl Style {
    /// Wrap `text` in the SGR `code` when colour is enabled.
    fn paint(self, code: &str, text: &str) -> String {
        if self.is_coloured {
            format!("\u{1b}[{code}m{text}\u{1b}[0m")
        } else {
            text.to_owned()
        }
    }
}

/// Abbreviate a commit SHA for display.
fn short_sha(sha: &str) -> String {
    sha.chars().take(SHORT_SHA_LENGTH).collect()
}

/// Describe a tally in words.
fn describe_counts(counts: Counts) -> String {
    let unknown = if counts.unknown > 0 {
        format!(", {} unknown", counts.unknown)
    } else {
        String::new()
    };
    format!(
        "{} satisfied, {} failed, {} pending{unknown}",
        counts.satisfied, counts.failed, counts.pending
    )
}

/// Describe why no verdict is available yet.
const fn describe_blocking(blocking: Blocking) -> &'static str {
    match blocking {
        Blocking::Starting => "reading the pull request",
        Blocking::NoChecks => "no checks have been reported for this revision yet",
        Blocking::ChecksPending => "checks are still running",
        Blocking::EvidenceIncomplete(_) => "the last read was incomplete; reading again",
        Blocking::UpstreamUnavailable => "GitHub could not be read; trying again",
        Blocking::Verifying => "checks finished; confirming with a final read",
    }
}

/// Write the transcript header naming the target.
///
/// # Errors
///
/// Returns the I/O error from the stream.
pub(crate) fn write_header(out: &mut dyn Write, target_url: &str) -> io::Result<()> {
    writeln!(out, "Watching {}", for_display(target_url))
}

/// Writes progress lines as the observation changes.
pub(crate) struct HumanProgress<'a> {
    /// Destination stream.
    out: &'a mut dyn Write,
    /// Tally most recently written for the head being observed.
    last_tally: Option<Counts>,
}

impl<'a> HumanProgress<'a> {
    /// Report progress to `out`.
    pub(crate) fn new(out: &'a mut dyn Write) -> Self {
        Self {
            out,
            last_tally: None,
        }
    }
}

impl ProgressSink for HumanProgress<'_> {
    fn report(&mut self, progress: &Progress) -> io::Result<()> {
        match progress {
            Progress::Pinned { head_sha } => {
                writeln!(self.out, "Revision {}", for_display(&short_sha(head_sha)))
            }
            Progress::HeadChanged { from, to } => {
                self.last_tally = None;
                writeln!(
                    self.out,
                    "Head moved from {} to {}; starting again",
                    for_display(&short_sha(from)),
                    for_display(&short_sha(to))
                )
            }
            Progress::Checks { counts, .. } => {
                // Two checks can swap states and leave the tally as it was;
                // a line that repeats the last one tells a reader nothing.
                if self.last_tally.replace(*counts) == Some(*counts) {
                    return Ok(());
                }
                writeln!(self.out, "Checks: {}", describe_counts(*counts))
            }
            Progress::Blocked(blocking) => {
                writeln!(self.out, "Waiting: {}", describe_blocking(*blocking))
            }
        }?;
        self.out.flush()
    }
}

/// Discards progress; machine single-result framing prints only the result.
pub(crate) struct NoProgress;

impl ProgressSink for NoProgress {
    fn report(&mut self, _progress: &Progress) -> io::Result<()> {
        Ok(())
    }
}

/// What the final summary needs beyond the snapshot.
pub(crate) struct Summary<'a> {
    /// The verified verdict.
    pub(crate) verdict: Verdict,
    /// Snapshot the verdict rests on.
    pub(crate) snapshot: &'a Snapshot,
    /// Maximum checks to list.
    pub(crate) limit: usize,
    /// Current time, for the snapshot's age.
    pub(crate) now: DateTime<Utc>,
    /// Decoration policy.
    pub(crate) style: Style,
}

/// Write the final summary of a completed observation.
///
/// # Errors
///
/// Returns the I/O error from the stream.
pub(crate) fn write_summary(out: &mut dyn Write, summary: &Summary<'_>) -> io::Result<()> {
    let snapshot = summary.snapshot;
    let headline = match summary.verdict {
        Verdict::Satisfied => summary.style.paint("32", "✔ CI satisfied"),
        Verdict::Failed => summary.style.paint("31", "✖ CI failed"),
    };
    let age = (summary.now - snapshot.observed_at).num_seconds().max(0);
    writeln!(
        out,
        "{headline} for {}: {} (all observed checks; read {age}s ago)",
        for_display(&short_sha(&snapshot.head_sha)),
        describe_counts(Counts::of(&snapshot.checks)),
    )?;
    if summary.verdict == Verdict::Failed {
        write_failures(out, &snapshot.checks, summary.limit)?;
    }
    out.flush()
}

/// List failed checks with their links, up to `limit`.
fn write_failures(out: &mut dyn Write, checks: &[CheckRecord], limit: usize) -> io::Result<()> {
    let failures = || display_order(checks).take_while(|check| check.state == CheckState::Failure);
    for check in failures().take(limit) {
        match &check.url {
            Some(url) => writeln!(
                out,
                "  ✖ {}  {}",
                for_display(&check.name),
                for_display(url)
            ),
            None => writeln!(out, "  ✖ {}", for_display(&check.name)),
        }?;
    }
    let hidden = failures().count().saturating_sub(limit);
    if hidden > 0 {
        writeln!(out, "  … and {hidden} more failed checks")?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "human_tests.rs"]
mod tests;
