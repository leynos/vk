//! Inputs, effects, and outcomes of the observation state machine.

use super::super::budget::DeferralReason;
use super::super::snapshot::{Base, CheckChange, Counts, IncompleteReason, PrState, Snapshot};

/// Identifies one snapshot request, so a late response can be recognized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ticket(pub(crate) u64);

/// What the observation does when the pull request head moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HeadPolicy {
    /// Observe one head and stop if it moves. `Some` requires that exact
    /// head from the first read; `None` pins whichever head is read first.
    Pin(Option<String>),
    /// Discard the evidence and start again on each new head.
    Follow,
}

/// A verdict awaiting confirmation, with the base it was proposed against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// Verdict the next read must reproduce.
    pub(super) verdict: Verdict,
    /// Base the confirming read must still report.
    pub(super) base: Base,
}

/// Why a snapshot is being fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// An ordinary reconciliation.
    Routine,
    /// The final re-read that confirms a terminal candidate.
    Verification,
}

/// Why a snapshot request produced no snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FetchFailure {
    /// A timeout, server error, or rate limit; a later read may succeed.
    Transient,
    /// The credential cannot read the target.
    AccessDenied,
    /// The response was not the expected shape.
    Protocol,
    /// The shared request budget did not admit the read; nothing was sent.
    Deferred(DeferralReason),
}

/// Something that happened outside the state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Input {
    /// Observation begins.
    Start,
    /// A snapshot request completed.
    Snapshot {
        /// Request the snapshot answers.
        ticket: Ticket,
        /// What was read.
        snapshot: Snapshot,
    },
    /// A snapshot request failed.
    FetchFailed {
        /// Request that failed.
        ticket: Ticket,
        /// Why it failed.
        failure: FetchFailure,
    },
    /// The pacing interval after a `Wait` effect elapsed.
    TickElapsed,
    /// The overall deadline expired.
    DeadlineExpired,
    /// The caller cancelled observation.
    Cancelled,
}

/// A definitive CI verdict for the pinned revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Complete evidence satisfies the selection.
    Satisfied,
    /// Complete evidence shows a failed check.
    Failed,
}

/// What currently prevents a verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Blocking {
    /// No snapshot has been read yet.
    Starting,
    /// The revision has no checks yet.
    NoChecks,
    /// Some checks are still running.
    ChecksPending,
    /// The last read was partial.
    EvidenceIncomplete(IncompleteReason),
    /// The last read failed transiently.
    UpstreamUnavailable,
    /// A terminal candidate is being confirmed.
    Verifying,
    /// The shared request budget is holding reads back.
    Deferred(DeferralReason),
}

impl Blocking {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::NoChecks => "no_checks",
            Self::ChecksPending => "checks_pending",
            Self::EvidenceIncomplete(_) => "evidence_incomplete",
            Self::UpstreamUnavailable => "upstream_unavailable",
            Self::Verifying => "verifying",
            Self::Deferred(reason) => reason.as_str(),
        }
    }
}

/// Why observation ended without a verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The head is not the pinned one.
    Superseded {
        /// Head the observation was pinned to.
        pinned: String,
        /// Head found on the pull request.
        found: String,
    },
    /// The workflow run is on another attempt than the pinned one.
    AttemptSuperseded {
        /// Attempt the observation was pinned to.
        pinned: u64,
        /// Attempt the run is on.
        found: u64,
    },
    /// The pull request closed or merged with CI unresolved.
    TargetClosed(PrState),
    /// A terminal check has a conclusion that cannot be classified.
    Unclassifiable,
    /// The evidence cannot be completed.
    EvidenceIncomplete(IncompleteReason),
    /// The credential cannot read the target.
    AccessDenied,
    /// GitHub answered in an unexpected shape.
    Protocol,
    /// The deadline expired.
    Timeout {
        /// Last snapshot read, if any.
        last: Option<Box<Snapshot>>,
        /// What was preventing a verdict.
        blocking: Blocking,
    },
    /// The caller cancelled.
    Interrupted,
}

/// How an observation ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// A verified verdict with the snapshot that established it.
    Completed {
        /// The verdict.
        verdict: Verdict,
        /// Verification snapshot the verdict rests on.
        snapshot: Box<Snapshot>,
    },
    /// No verdict.
    Stopped(Stop),
}

/// A change worth telling the reader about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Progress {
    /// Observation is pinned to this revision.
    Pinned {
        /// Full SHA of the commit observed.
        head_sha: String,
        /// Attempt observed, for a workflow run.
        attempt: Option<u64>,
    },
    /// The head moved and observation started again on the new one.
    HeadChanged {
        /// Head that was being observed.
        from: String,
        /// Head now being observed.
        to: String,
    },
    /// A read found checks in a different state from the read before, or
    /// was the first read of its head.
    Checks {
        /// Tally over the complete collection.
        counts: Counts,
        /// Checks whose state changed; empty for the first read of a head,
        /// which has nothing to compare with.
        changes: Vec<CheckChange>,
    },
    /// The reason no verdict is available changed.
    Blocked(Blocking),
}

/// Work the state machine asks its driver to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Fetch a snapshot and answer with this ticket.
    Fetch {
        /// Ticket to return with the response.
        ticket: Ticket,
        /// Why the snapshot is wanted.
        purpose: Purpose,
    },
    /// Wait one pacing interval, then send [`Input::TickElapsed`].
    Wait,
    /// Tell the reader about a change.
    Report(Progress),
    /// Stop with this outcome.
    Finish(Outcome),
}
