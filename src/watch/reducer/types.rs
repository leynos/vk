//! Inputs, effects, and outcomes of the observation state machine.

use super::super::budget::DeferralReason;
use super::super::snapshot::{CheckChange, Counts, IncompleteReason, PrState, Snapshot};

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
    /// The credential could not be used: the key is unreadable, invalid, or
    /// unable to sign. Distinct from [`Self::AccessDenied`], which is about
    /// what the installation may read rather than whether it can authenticate
    /// at all.
    Signing,
    /// The response was not the expected shape.
    Protocol,
    /// Local request construction failed.
    InvalidRequest,
    /// The shared request budget did not admit the read; nothing was sent.
    Deferred(DeferralReason),
    /// The checks the base branch requires cannot be established.
    Requirements(PolicyLoss),
    /// The base branch requires no checks.
    NoRequiredChecks,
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
    /// The event stream changed state or delivered an event.
    Stream(StreamSignal),
    /// The overall deadline expired.
    DeadlineExpired,
    /// The caller cancelled observation.
    Cancelled,
}

/// Whether the observation uses an event stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamPolicy {
    /// Poll only; stream inputs are ignored.
    Off,
    /// Use a stream when one can be had, and poll otherwise.
    Preferred,
    /// End the observation when no stream can be had.
    Required,
}

/// Why the checks a branch requires cannot be established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PolicyLoss {
    /// The rules that apply to the branch cannot be read.
    RulesInaccessible,
    /// Branch protection cannot be read, so it cannot be ruled out.
    ProtectionInaccessible,
    /// A rule requires checks in a way that cannot be mapped to check names.
    UnsupportedRule,
    /// More rules apply than are read.
    TooManyRules,
}

impl PolicyLoss {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::RulesInaccessible => "rules_inaccessible",
            Self::ProtectionInaccessible => "branch_protection_inaccessible",
            Self::UnsupportedRule => "unsupported_rule",
            Self::TooManyRules => "too_many_rules",
        }
    }

    /// One clause saying why, for a person.
    pub(crate) const fn describe(self) -> &'static str {
        match self {
            Self::RulesInaccessible => "the rules for the base branch cannot be read",
            Self::ProtectionInaccessible => concat!(
                "branch protection for the base branch cannot be read; ",
                "the App needs the Administration: read permission",
            ),
            Self::UnsupportedRule => "a rule requires workflows, which vk cannot map to checks",
            Self::TooManyRules => "more rules apply to the base branch than vk reads",
        }
    }
}

/// Why no event stream is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamLoss {
    /// The account is not enrolled in the Event Streams preview.
    NotEnabled,
    /// The installation holds as many subscriptions as it may.
    SubscriptionLimit,
    /// GitHub refused the subscription or the stream.
    Forbidden,
    /// GitHub does not know the pull request or the subscription.
    NotFound,
    /// GitHub ended the subscription.
    SubscriptionEnded,
    /// GitHub answered in an unexpected shape.
    Protocol,
    /// Local request construction failed.
    InvalidRequest,
    /// A renewal failed locally, retaining the historical token failure reason.
    InvalidRenewal,
    /// The shared request budget is holding the subscription back.
    Deferred,
    /// The connection failed, went quiet, or was closed.
    Disconnected,
    /// The stream is being reopened with a renewed token.
    TokenRenewal,
}

impl StreamLoss {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::NotEnabled => "event_streams_not_enabled",
            Self::SubscriptionLimit => "subscription_limit",
            Self::Forbidden | Self::InvalidRenewal => "event_stream_forbidden",
            Self::NotFound => "event_stream_not_found",
            Self::SubscriptionEnded => "subscription_ended",
            Self::Protocol | Self::InvalidRequest => "event_stream_protocol",
            Self::Deferred => "event_stream_deferred",
            Self::Disconnected => "event_stream_disconnected",
            Self::TokenRenewal => "event_stream_token_renewal",
        }
    }

    /// One clause saying why, for a person.
    pub(crate) const fn describe(self) -> &'static str {
        match self {
            Self::NotEnabled => "event streams are not enabled for this account",
            Self::SubscriptionLimit => "the installation has no event subscriptions to spare",
            Self::Forbidden => "GitHub refused the event subscription",
            Self::NotFound => "GitHub found nothing to subscribe to",
            Self::SubscriptionEnded => "GitHub ended the event subscription",
            Self::InvalidRequest => "vk could not build the event stream request",
            Self::InvalidRenewal => "vk could not build the token renewal request",
            Self::Protocol => "the event stream was not in the expected form",
            Self::Deferred => "the shared request budget is holding the event stream back",
            Self::Disconnected => "the event stream is disconnected",
            Self::TokenRenewal => "the event stream is reopening with a renewed token",
        }
    }
}

/// What the event stream adapter tells the observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamSignal {
    /// The stream is attached; changes from now on are announced.
    Attached,
    /// The stream is not attached for now; the adapter keeps trying.
    Detached(StreamLoss),
    /// No stream can be had; the adapter has given up.
    Unavailable(StreamLoss),
    /// Something about the pull request changed.
    Hint,
}

/// How the observation learns of changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transport {
    /// Reads on a timer.
    Poll,
    /// Reads when the event stream announces a change.
    Sse,
    /// The event stream, plus reads on a timer for what it does not cover.
    Hybrid,
}

impl Transport {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Poll => "poll",
            Self::Sse => "sse",
            Self::Hybrid => "hybrid",
        }
    }
}

/// How long to pause before the next routine read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cadence {
    /// The polling interval: nothing else announces changes.
    Routine,
    /// A long safety interval: the event stream announces changes.
    Safety,
}

/// A definitive CI verdict for the pinned revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(clap::ValueEnum))]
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
    /// The credential cannot be used: the key is unreadable, invalid, or
    /// cannot sign.
    Signing,
    /// GitHub answered in an unexpected shape.
    Protocol,
    /// Local request construction failed.
    InvalidRequest,
    /// An event stream was required and cannot be had.
    StreamUnavailable(StreamLoss),
    /// Required checks were asked for and cannot be established.
    RequirementsUnavailable(PolicyLoss),
    /// Required checks were asked for and the base branch requires none.
    NoRequiredChecks,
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
    /// The way the observation learns of changes was decided or changed.
    Transport {
        /// How changes are learned of from now on.
        mode: Transport,
        /// Why no event stream is attached, when polling for that reason.
        reason: Option<StreamLoss>,
    },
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
    /// Wait one interval of this cadence, then send [`Input::TickElapsed`].
    Wait(Cadence),
    /// Tell the reader about a change.
    Report(Progress),
    /// Stop with this outcome.
    Finish(Outcome),
}
