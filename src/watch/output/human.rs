//! The human transcript: progress lines and a final summary.
//!
//! Output is append-only so that it stays useful when captured to a file.
//! Symbols and colour repeat what the words already say, and every name that
//! came from GitHub is sanitized before display.

use std::io::{self, Write};
use std::time::Duration;

use chrono::{DateTime, Utc};

use super::Silence;
use super::result::{display_order, failed_required};
use crate::watch::budget::DeferralReason;
use crate::watch::observe::ProgressSink;
use crate::watch::reducer::{Blocking, Progress, StreamLoss, Transport, Verdict};
use crate::watch::sanitize::for_display;
use crate::watch::snapshot::{CheckRecord, CheckState, Counts, Snapshot};

/// Characters of a commit SHA shown to a person.
const SHORT_SHA_LENGTH: usize = 12;

/// How far the human transcript is decorated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Style {
    /// Emit ANSI colour sequences.
    pub(crate) is_coloured: bool,
    /// Leave out the symbols that only repeat the words (`--plain`).
    pub(crate) is_plain: bool,
}

impl Style {
    /// Words only: no symbol and no colour.
    pub(crate) const PLAIN: Self = Self {
        is_coloured: false,
        is_plain: true,
    };

    /// Symbols, with colour when `is_coloured`.
    pub(crate) const fn decorated(is_coloured: bool) -> Self {
        Self {
            is_coloured,
            is_plain: false,
        }
    }

    /// `symbol` unless the transcript is plain.
    const fn mark(self, symbol: &'static str) -> &'static str {
        if self.is_plain { "" } else { symbol }
    }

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

/// What a transcript is about, which decides how it words progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subject {
    /// The checks of a pull request revision.
    Checks,
    /// One attempt of a workflow run and its jobs.
    Run,
}

impl Subject {
    /// Label of the tally line.
    const fn tally_label(self) -> &'static str {
        match self {
            Self::Checks => "Checks",
            Self::Run => "Jobs",
        }
    }
}

/// Say how the watch learns of changes from now on.
fn describe_transport(mode: Transport, reason: Option<StreamLoss>) -> String {
    match (mode, reason) {
        (Transport::Sse, _) => "Listening for events from GitHub".to_owned(),
        (Transport::Hybrid, _) => {
            "Listening for events from GitHub; commit statuses are polled".to_owned()
        }
        (Transport::Poll, Some(loss)) => format!("Polling: {}", loss.describe()),
        (Transport::Poll, None) => "Polling".to_owned(),
    }
}

/// Describe why the shared request budget is holding reads back.
const fn describe_deferral(reason: DeferralReason) -> &'static str {
    match reason {
        DeferralReason::Reserve => {
            "the shared GitHub allowance is down to its reserve; reads resume when it resets"
        }
        DeferralReason::Cooldown => "GitHub asked for a pause; reads resume when it ends",
        DeferralReason::Busy => "other requests to GitHub are in flight; trying again",
        DeferralReason::LedgerUnavailable => {
            "the quota ledger could not be used; no reads are sent without it"
        }
    }
}

/// Describe why no verdict is available yet.
const fn describe_blocking(subject: Subject, blocking: Blocking) -> &'static str {
    match (blocking, subject) {
        (Blocking::Starting, _) => "reading from GitHub",
        (Blocking::NoChecks, _) => "no checks have been reported for this revision yet",
        (Blocking::ChecksPending, Subject::Checks) => "checks are still running",
        (Blocking::ChecksPending, Subject::Run) => "the run is still in progress",
        (Blocking::EvidenceIncomplete(_), _) => "the last read was incomplete; reading again",
        (Blocking::UpstreamUnavailable, _) => "GitHub could not be read; trying again",
        (Blocking::Verifying, Subject::Checks) => "checks finished; confirming with a final read",
        (Blocking::Verifying, Subject::Run) => "the run finished; confirming with a final read",
        (Blocking::Deferred(deferral), _) => describe_deferral(deferral.reason),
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
    /// What is being observed, once the first read says.
    subject: Subject,
    /// How long nothing has been written.
    silence: Silence,
}

impl<'a> HumanProgress<'a> {
    /// Report progress to `out`.
    pub(crate) fn new(out: &'a mut dyn Write) -> Self {
        Self {
            out,
            last_tally: None,
            subject: Subject::Checks,
            silence: Silence::default(),
        }
    }
}

impl ProgressSink for HumanProgress<'_> {
    fn idle(&mut self, elapsed: Duration) -> io::Result<()> {
        if !self.silence.is_heartbeat_due(elapsed) {
            return Ok(());
        }
        let minutes = elapsed.as_secs().checked_div(60).unwrap_or_default();
        writeln!(self.out, "Still watching after {minutes}m")?;
        self.out.flush()
    }

    fn report(&mut self, progress: &Progress) -> io::Result<()> {
        self.silence.end();
        match progress {
            Progress::Pinned { head_sha, attempt } => {
                let revision = for_display(&short_sha(head_sha));
                match attempt {
                    Some(attempt) => {
                        self.subject = Subject::Run;
                        writeln!(self.out, "Revision {revision}, attempt {attempt}")
                    }
                    None => writeln!(self.out, "Revision {revision}"),
                }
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
                let label = self.subject.tally_label();
                writeln!(self.out, "{label}: {}", describe_counts(*counts))
            }
            Progress::Blocked(blocking) => {
                let reason = describe_blocking(self.subject, *blocking);
                writeln!(self.out, "Waiting: {reason}")
            }
            Progress::Transport { mode, reason } => {
                writeln!(self.out, "{}", describe_transport(*mode, *reason))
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
    /// Whether the verdict is over the required checks only.
    pub(crate) is_required: bool,
}

/// Write the final summary of a completed observation.
///
/// # Errors
///
/// Returns the I/O error from the stream.
pub(crate) fn write_summary(out: &mut dyn Write, summary: &Summary<'_>) -> io::Result<()> {
    let snapshot = summary.snapshot;
    let style = summary.style;
    let headline = match summary.verdict {
        Verdict::Satisfied => style.paint("32", &format!("{}CI satisfied", style.mark("✔ "))),
        Verdict::Failed => style.paint("31", &format!("{}CI failed", style.mark("✖ "))),
    };
    let age = (summary.now - snapshot.observed_at).num_seconds().max(0);
    let revision = for_display(&short_sha(&snapshot.head_sha));
    let tally = describe_counts(Counts::of(snapshot.reported()));
    let (attempt, selection) = match (snapshot.attempt, summary.is_required) {
        (Some(attempt), _) => (format!(", attempt {attempt}"), "jobs of the run"),
        (None, true) => (String::new(), "required checks"),
        (None, false) => (String::new(), "all observed checks"),
    };
    writeln!(
        out,
        "{headline} for {revision}{attempt}: {tally} ({selection}; read {age}s ago)",
    )?;
    if summary.verdict == Verdict::Failed {
        write_failures(out, failure_listing(snapshot), summary)?;
        if has_only_optional_failures(summary) {
            writeln!(
                out,
                "  None of the failed checks is required to merge; --required decides on those alone."
            )?;
        }
    }
    out.flush()
}

/// Whether a pull request failed under the all-observed selection through
/// checks GitHub does not require, which a reader would otherwise take for a
/// revision that cannot merge.
fn has_only_optional_failures(summary: &Summary<'_>) -> bool {
    let reported = summary.snapshot.reported();
    let has_failure = reported
        .iter()
        .any(|check| check.state == CheckState::Failure);
    let is_all_observed_pull_request = summary.snapshot.attempt.is_none() && !summary.is_required;
    is_all_observed_pull_request && has_failure && failed_required(reported) == Some(0)
}

/// The records whose failures explain a failed verdict.
///
/// A workflow run can fail without any job failing, for instance when it
/// could not start; the run itself is then the only thing to point at.
fn failure_listing(snapshot: &Snapshot) -> &[CheckRecord] {
    let reported = snapshot.reported();
    if reported
        .iter()
        .any(|record| record.state == CheckState::Failure)
    {
        reported
    } else {
        &snapshot.checks
    }
}

/// List failed checks with their links, up to the summary's limit.
fn write_failures(
    out: &mut dyn Write,
    checks: &[CheckRecord],
    summary: &Summary<'_>,
) -> io::Result<()> {
    let failures = || display_order(checks).take_while(|check| check.state == CheckState::Failure);
    let mark = summary.style.mark("✖ ");
    let window = super::Window::new(failures().count(), summary.limit);
    for check in window.visible(failures()) {
        let marking = if check.is_required == Some(true) {
            " (required)"
        } else {
            ""
        };
        let link = check
            .url
            .as_deref()
            .map_or_else(String::new, |url| format!("  {}", for_display(url)));
        writeln!(out, "  {mark}{}{marking}{link}", for_display(&check.name))?;
    }
    let hidden = window.hidden();
    if hidden > 0 {
        let more = summary.style.mark("… ");
        writeln!(out, "  {more}and {hidden} more failed checks")?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "human_tests.rs"]
mod tests;
