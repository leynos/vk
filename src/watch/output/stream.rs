//! The JSON Lines progress stream written for `--json --stream`.
//!
//! Each line is one self-describing record with an invocation-local
//! sequence number. Records are VK's own vocabulary, not GitHub's events,
//! and say only what changed: a quiet observation writes nothing. The stream
//! of a completed observation ends with the result document; any other
//! ending leaves the records already written valid and reports a diagnostic
//! on stderr instead.

use std::io::{self, Write};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;

use super::Silence;
use crate::watch::diagnostic::SCHEMA_VERSION;
use crate::watch::observe::ProgressSink;
use crate::watch::reducer::{Blocking, Progress, StreamLoss, Transport};
use crate::watch::snapshot::{CheckChange, CheckState, Counts};

/// Document discriminator of every record but the final result.
const EVENT_KIND: &str = "vk.watch.event";

/// One line of the stream.
#[derive(Debug, Serialize)]
struct Record<'a> {
    /// Breaking-change counter shared with the result document.
    schema_version: &'static str,
    /// Document discriminator.
    kind: &'static str,
    /// Position of this record in the invocation's stream, from zero.
    sequence: u64,
    /// When the record was written.
    observed_at: String,
    /// What happened.
    #[serde(flatten)]
    event: Event<'a>,
}

/// What a record reports.
#[derive(Debug, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Event<'a> {
    /// Observation is bound to a revision.
    Started {
        /// What is being observed.
        target: Target<'a>,
        /// Head the observation is bound to.
        head_sha: &'a str,
        /// Attempt the observation is bound to, for a workflow run.
        #[serde(skip_serializing_if = "Option::is_none")]
        attempt: Option<u64>,
        /// Transport in use.
        transport: &'static str,
        /// Why no event stream is attached, when polling for that reason.
        #[serde(skip_serializing_if = "Option::is_none")]
        transport_reason: Option<&'static str>,
    },
    /// The way the watch learns of changes changed.
    TransportChanged {
        /// Transport in use from now on.
        transport: &'static str,
        /// Why no event stream is attached, when polling for that reason.
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'static str>,
    },
    /// The head moved and observation started again.
    HeadChanged {
        /// Head that was being observed.
        from: &'a str,
        /// Head now being observed.
        to: &'a str,
    },
    /// One check changed state between two reads.
    CheckChanged {
        /// The check.
        check: Check<'a>,
        /// Earlier state; null when the check is new.
        from: Option<&'static str>,
        /// Later state; null when the check is gone.
        to: Option<&'static str>,
    },
    /// The tally after a read that found something new.
    Snapshot {
        /// Head the tally is for.
        head_sha: &'a str,
        /// Tally over the complete collection.
        counts: Counts,
        /// How many `check_changed` records precede this one for the read.
        check_changes: Changes,
    },
    /// A read could not be used and will be repeated.
    Deferred {
        /// Stable reason name.
        reason: &'static str,
    },
    /// Nothing has changed for a while and the watch is still running.
    Heartbeat {
        /// Whole seconds since the watch began observing.
        elapsed_seconds: u64,
    },
}

/// The observed target.
#[derive(Debug, Serialize)]
struct Target<'a> {
    /// Target kind.
    #[serde(rename = "type")]
    kind: &'static str,
    /// Canonical URL.
    url: &'a str,
}

/// Identity of a check.
#[derive(Debug, Serialize)]
struct Check<'a> {
    /// Check-run name or status context.
    name: &'a str,
    /// `check_run`, `status`, or `job`.
    kind: &'static str,
}

/// Bound applied to the `check_changed` records of one read.
#[derive(Debug, Serialize)]
struct Changes {
    /// Checks that changed.
    total: usize,
    /// Changes written as records.
    returned: usize,
    /// Whether some changes were not written.
    truncated: bool,
}

/// What a stream needs to know about the invocation.
pub(crate) struct StreamContext<'a, N> {
    /// Stable name of the target kind.
    pub(crate) target_kind: &'static str,
    /// Canonical URL of the target.
    pub(crate) target_url: &'a str,
    /// Most `check_changed` records written for one read.
    pub(crate) limit: usize,
    /// Reads the wall clock.
    pub(crate) now: N,
}

/// Writes progress as JSON Lines.
pub(crate) struct StreamProgress<'a, N> {
    /// Destination stream.
    out: &'a mut dyn Write,
    /// Invocation facts.
    context: StreamContext<'a, N>,
    /// Sequence number of the next record.
    sequence: u64,
    /// Head most recently reported; empty until the stream has started.
    head_sha: String,
    /// Transport most recently reported, with the reason for polling.
    transport: (Transport, Option<StreamLoss>),
    /// How long nothing has been written.
    silence: Silence,
}

impl<'a, N: Fn() -> DateTime<Utc>> StreamProgress<'a, N> {
    /// Stream progress to `out`.
    pub(crate) fn new(out: &'a mut dyn Write, context: StreamContext<'a, N>) -> Self {
        Self {
            out,
            context,
            sequence: 0,
            head_sha: String::new(),
            transport: (Transport::Poll, None),
            silence: Silence::default(),
        }
    }

    /// The sequence number the terminal result record must carry.
    pub(crate) const fn next_sequence(&self) -> u64 {
        self.sequence
    }

    /// Write one record and advance the sequence.
    fn write(&mut self, event: Event<'_>) -> io::Result<()> {
        let record = Record {
            schema_version: SCHEMA_VERSION,
            kind: EVENT_KIND,
            sequence: self.sequence,
            observed_at: (self.context.now)().to_rfc3339_opts(SecondsFormat::Secs, true),
            event,
        };
        serde_json::to_writer(&mut *self.out, &record)?;
        self.out.write_all(b"\n")?;
        self.sequence += 1;
        self.silence.end();
        Ok(())
    }

    /// Write the changes of one read, bounded, then its tally.
    fn write_checks(&mut self, counts: Counts, changes: &[CheckChange]) -> io::Result<()> {
        let window = super::Window::new(changes.len(), self.context.limit);
        for change in window.visible(changes.iter()) {
            self.write(Event::CheckChanged {
                check: Check {
                    name: &change.name,
                    kind: change.kind.as_str(),
                },
                from: change.from.map(CheckState::as_str),
                to: change.to.map(CheckState::as_str),
            })?;
        }
        let head_sha = self.head_sha.clone();
        self.write(Event::Snapshot {
            head_sha: &head_sha,
            counts,
            check_changes: Changes {
                total: window.total,
                returned: window.returned,
                truncated: window.hidden() > 0,
            },
        })
    }
}

/// The reason a blocking state is worth a `deferred` record, if it is.
///
/// Waiting for checks is the ordinary state of a watch and is already told
/// by the tally; only a read that must be repeated is reported.
const fn deferral(blocking: Blocking) -> Option<&'static str> {
    match blocking {
        Blocking::UpstreamUnavailable | Blocking::EvidenceIncomplete(_) | Blocking::Deferred(_) => {
            Some(blocking.as_str())
        }
        Blocking::Starting | Blocking::NoChecks | Blocking::ChecksPending | Blocking::Verifying => {
            None
        }
    }
}

impl<N: Fn() -> DateTime<Utc>> ProgressSink for StreamProgress<'_, N> {
    fn report(&mut self, progress: &Progress) -> io::Result<()> {
        match progress {
            Progress::Pinned { head_sha, attempt } => {
                self.head_sha.clone_from(head_sha);
                let target = Target {
                    kind: self.context.target_kind,
                    url: self.context.target_url,
                };
                let (transport, reason) = self.transport;
                self.write(Event::Started {
                    target,
                    head_sha,
                    attempt: *attempt,
                    transport: transport.as_str(),
                    transport_reason: reason.map(StreamLoss::as_str),
                })
            }
            Progress::HeadChanged { from, to } => {
                self.head_sha.clone_from(to);
                self.write(Event::HeadChanged { from, to })
            }
            Progress::Checks { counts, changes } => self.write_checks(*counts, changes),
            Progress::Blocked(blocking) => match deferral(*blocking) {
                Some(reason) => self.write(Event::Deferred { reason }),
                None => return Ok(()),
            },
            Progress::Transport { mode, reason } => {
                self.transport = (*mode, *reason);
                // Before the first record, `started` carries the transport.
                if self.head_sha.is_empty() {
                    return Ok(());
                }
                self.write(Event::TransportChanged {
                    transport: mode.as_str(),
                    reason: reason.map(StreamLoss::as_str),
                })
            }
        }?;
        self.out.flush()
    }

    fn idle(&mut self, elapsed: Duration) -> io::Result<()> {
        // A watch held back before its first read is as silent as any
        // other, so a heartbeat may precede `started`, as `deferred` may.
        if !self.silence.is_heartbeat_due(elapsed) {
            return Ok(());
        }
        self.write(Event::Heartbeat {
            elapsed_seconds: elapsed.as_secs(),
        })?;
        self.out.flush()
    }
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
