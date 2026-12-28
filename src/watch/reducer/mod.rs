//! The observation state machine.
//!
//! [`WatchState::step`] consumes one [`Input`] and returns the [`Effect`]s
//! the driver must carry out. It performs no I/O and reads no clock, so the
//! sequencing rules that protect a verdict are tested without a network:
//!
//! - a verdict is published only from a complete snapshot fetched as a
//!   verification, after an earlier complete snapshot of the same head and
//!   base proposed the same verdict;
//! - a head that moves ends a pinned observation, and starts a following
//!   one again with no evidence carried over;
//! - a response to a request that is no longer awaited changes nothing;
//! - with an event stream, the first read follows the first word from the
//!   stream, and a read that an event overtook is never the basis of a
//!   verdict;
//! - nothing happens after the observation has finished.

mod stream;
mod types;

use stream::StreamState;
pub(crate) use types::{
    Blocking, Cadence, Effect, FetchFailure, HeadPolicy, Input, Outcome, PolicyLoss, Progress,
    Purpose, Stop, StreamLoss, StreamPolicy, StreamSignal, Ticket, Transport, Verdict,
};

use super::snapshot::{
    Base, CheckKind, Completeness, Counts, PrState, Requirement, Snapshot, check_changes,
};
use super::verdict::{Evaluation, evaluate};

/// Where the observation stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    /// Not yet started.
    Idle,
    /// Started, and waiting to hear whether an event stream is attached.
    Attaching,
    /// A snapshot request is outstanding.
    Fetching {
        /// Ticket of the outstanding request.
        ticket: Ticket,
        /// What the request is confirming, for a verification.
        candidate: Option<Candidate>,
    },
    /// Pacing before the next routine snapshot.
    Waiting,
    /// Finished; every later input is ignored.
    Done,
}

/// How a snapshot's head relates to the head being observed.
enum Binding {
    /// The first read; report the head now observed.
    First(Progress),
    /// The same head as before.
    Unchanged,
    /// A new head that the observation follows; report the move.
    Moved(Progress),
    /// A new head that ends a pinned observation.
    Superseded(Stop),
}

/// State of one observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchState {
    /// Head the observation is bound to, once known.
    pinned_head: Option<String>,
    /// Whether a moved head restarts the observation instead of ending it.
    follows_head: bool,
    /// Attempt of a workflow run the observation is bound to, once known.
    pinned_attempt: Option<u64>,
    /// Ticket number for the next request.
    next_ticket: u64,
    /// Current phase.
    phase: Phase,
    /// Most recent accepted snapshot.
    last: Option<Box<Snapshot>>,
    /// Most recent complete snapshot: the one progress and a timeout describe.
    last_complete: Option<Box<Snapshot>>,
    /// What currently prevents a verdict.
    blocking: Blocking,
    /// What is known of the event stream.
    stream: StreamState,
    /// Whether the outstanding read was overtaken by an event or an
    /// attachment, and so may describe a state that no longer holds.
    is_overtaken: bool,
}

impl WatchState {
    /// Create the state for an observation under `policy`.
    pub(crate) fn new(policy: HeadPolicy) -> Self {
        let (pinned_head, follows_head) = match policy {
            HeadPolicy::Pin(expected) => (expected, false),
            HeadPolicy::Follow => (None, true),
        };
        Self {
            pinned_head,
            follows_head,
            pinned_attempt: None,
            next_ticket: 0,
            phase: Phase::Idle,
            last: None,
            last_complete: None,
            blocking: Blocking::Starting,
            stream: StreamState::default(),
            is_overtaken: false,
        }
    }

    /// Require a workflow run to be on `attempt` from the first read.
    ///
    /// Without this, the observation pins whichever attempt it reads first.
    pub(crate) const fn expecting_attempt(mut self, attempt: Option<u64>) -> Self {
        self.pinned_attempt = attempt;
        self
    }

    /// Apply one input and return the effects it causes.
    pub(crate) fn step(&mut self, input: Input) -> Vec<Effect> {
        match (&self.phase, input) {
            (Phase::Done, _) => Vec::new(),
            (_, Input::Cancelled) => self.finish(Outcome::Stopped(Stop::Interrupted)),
            (_, Input::DeadlineExpired) => {
                let stop = Stop::Timeout {
                    last: self.last_complete.take(),
                    blocking: self.blocking,
                };
                self.finish(Outcome::Stopped(stop))
            }
            (Phase::Idle, Input::Start) => self.start(),
            (Phase::Waiting, Input::TickElapsed) => vec![self.fetch(None)],
            (_, Input::Stream(signal)) => self.on_stream(signal),
            (
                Phase::Fetching { ticket, candidate },
                Input::Snapshot {
                    ticket: answered,
                    snapshot,
                },
            ) if *ticket == answered => {
                let saved_candidate = candidate.clone();
                self.accept(snapshot, saved_candidate)
            }
            (
                Phase::Fetching { ticket, .. },
                Input::FetchFailed {
                    ticket: answered,
                    failure,
                },
            ) if *ticket == answered => self.fetch_failed(failure),
            // Anything else is out of sequence: a late response, a duplicate
            // start, or a tick nobody asked for.
            _ => Vec::new(),
        }
    }

    /// Handle the snapshot that answers the outstanding request.
    fn accept(&mut self, snapshot: Snapshot, candidate: Option<Candidate>) -> Vec<Effect> {
        if std::mem::take(&mut self.is_overtaken) {
            // A read that an event overtook may describe a state that no
            // longer holds: it binds, reports, and decides nothing, and is
            // repeated at once instead of after a pause.
            return vec![self.fetch(None)];
        }
        let mut effects = Vec::new();
        if let Some(stop) = self.bind_attempt(snapshot.attempt) {
            return self.finish(Outcome::Stopped(stop));
        }
        let bound_candidate = match self.bind(&snapshot.head_sha) {
            Binding::Superseded(stop) => return self.finish(Outcome::Stopped(stop)),
            Binding::Moved(progress) => {
                effects.push(Effect::Report(progress));
                None
            }
            Binding::First(progress) => {
                effects.push(Effect::Report(progress));
                candidate
            }
            Binding::Unchanged => candidate,
        };
        let boxed_snapshot = Box::new(snapshot);
        if boxed_snapshot.completeness == Completeness::Complete {
            effects.extend(self.report_checks(&boxed_snapshot));
            self.last_complete = Some(boxed_snapshot.clone());
        }
        self.last = Some(boxed_snapshot.clone());
        // The transport is told first, so that it is known when the head is.
        effects.splice(0..0, self.report_transport());
        effects.extend(self.decide(boxed_snapshot, bound_candidate.as_ref()));
        effects
    }

    /// Report the checks of a complete read that differ from the last
    /// complete read. A partial read is never reported: its checks may be
    /// unselected or missing, which would show checks that do not count, or
    /// removals that did not happen.
    fn report_checks(&self, snapshot: &Snapshot) -> Option<Effect> {
        let changes = self
            .last_complete
            .as_ref()
            .map(|last| check_changes(last.reported(), snapshot.reported()));
        changes
            .as_ref()
            .is_none_or(|delta| !delta.is_empty())
            .then(|| {
                Effect::Report(Progress::Checks {
                    counts: Counts::of(snapshot.reported()),
                    changes: changes.unwrap_or_default(),
                })
            })
    }

    /// Bind the observation to the attempt a workflow run snapshot reports.
    ///
    /// A run that has been re-run is a different execution of the same
    /// commit; it is never followed silently.
    fn bind_attempt(&mut self, found: Option<u64>) -> Option<Stop> {
        let match_id = found?;
        let pinned = *self.pinned_attempt.get_or_insert(match_id);
        (pinned != match_id).then_some(Stop::AttemptSuperseded {
            pinned,
            found: match_id,
        })
    }

    /// Bind the observation to the head a snapshot reports.
    fn bind(&mut self, found: &str) -> Binding {
        let is_first_read = self.last.is_none();
        let pinned_now = Progress::Pinned {
            head_sha: found.to_owned(),
            attempt: self.pinned_attempt,
        };
        let Some(pinned) = self.pinned_head.replace(found.to_owned()) else {
            return Binding::First(pinned_now);
        };
        if pinned == found {
            return if is_first_read {
                Binding::First(pinned_now)
            } else {
                Binding::Unchanged
            };
        }
        if !self.follows_head {
            // Keep the original pin, so a later input cannot adopt the new head.
            self.pinned_head = Some(pinned.clone());
            return Binding::Superseded(Stop::Superseded {
                pinned,
                found: found.to_owned(),
            });
        }
        // Nothing read for the old head says anything about the new one.
        self.last = None;
        self.last_complete = None;
        Binding::Moved(Progress::HeadChanged {
            from: pinned,
            to: found.to_owned(),
        })
    }

    /// Decide what an accepted snapshot means for the observation.
    fn decide(&mut self, snapshot: Box<Snapshot>, candidate: Option<&Candidate>) -> Vec<Effect> {
        if let Completeness::Incomplete(reason) = snapshot.completeness {
            if reason.is_transient() {
                return self.wait(Blocking::EvidenceIncomplete(reason));
            }
            return self.finish(Outcome::Stopped(Stop::EvidenceIncomplete(reason)));
        }
        let verdict = match evaluate(&snapshot.checks) {
            Evaluation::Satisfied => Verdict::Satisfied,
            Evaluation::Failed => Verdict::Failed,
            Evaluation::Unclassifiable => {
                return self.finish(Outcome::Stopped(Stop::Unclassifiable));
            }
            Evaluation::Pending => return self.still_pending(&snapshot),
        };
        let proposal = Candidate::proposed_by(&snapshot, verdict);
        if candidate == Some(&proposal) {
            return self.finish(Outcome::Completed { verdict, snapshot });
        }
        let mut effects = self.block(Blocking::Verifying);
        effects.push(self.fetch(Some(proposal)));
        effects
    }

    /// Continue waiting, unless the pull request can no longer make progress.
    fn still_pending(&mut self, snapshot: &Snapshot) -> Vec<Effect> {
        if snapshot.pr_state != PrState::Open {
            return self.finish(Outcome::Stopped(Stop::TargetClosed(snapshot.pr_state)));
        }
        let blocking = if snapshot.checks.is_empty() {
            Blocking::NoChecks
        } else {
            Blocking::ChecksPending
        };
        self.wait(blocking)
    }

    /// Handle a failure of the outstanding request.
    fn fetch_failed(&mut self, failure: FetchFailure) -> Vec<Effect> {
        // The pause that follows a failure is kept; the read after it is as
        // fresh as a read made now would be.
        self.is_overtaken = false;
        match failure {
            FetchFailure::Transient => self.wait(Blocking::UpstreamUnavailable),
            FetchFailure::Deferred(reason) => self.wait(Blocking::Deferred(reason)),
            FetchFailure::AccessDenied => self.finish(Outcome::Stopped(Stop::AccessDenied)),
            FetchFailure::Signing => self.finish(Outcome::Stopped(Stop::Signing)),
            FetchFailure::Protocol => self.finish(Outcome::Stopped(Stop::Protocol)),
            FetchFailure::Requirements(loss) => {
                self.finish(Outcome::Stopped(Stop::RequirementsUnavailable(loss)))
            }
            FetchFailure::NoRequiredChecks => self.finish(Outcome::Stopped(Stop::NoRequiredChecks)),
        }
    }

    /// Issue a snapshot request, as a verification when `candidate` is set.
    fn fetch(&mut self, candidate: Option<Candidate>) -> Effect {
        let ticket = Ticket(self.next_ticket);
        self.next_ticket += 1;
        let purpose = if candidate.is_some() {
            Purpose::Verification
        } else {
            Purpose::Routine
        };
        self.phase = Phase::Fetching { ticket, candidate };
        Effect::Fetch { ticket, purpose }
    }

    /// Pace before the next routine snapshot, reporting a changed reason.
    fn wait(&mut self, blocking: Blocking) -> Vec<Effect> {
        let mut effects = self.block(blocking);
        self.phase = Phase::Waiting;
        effects.push(Effect::Wait(self.cadence()));
        effects
    }

    /// Record what prevents a verdict, reporting it when it changed.
    fn block(&mut self, blocking: Blocking) -> Vec<Effect> {
        if self.blocking == blocking {
            return Vec::new();
        }
        self.blocking = blocking;
        vec![Effect::Report(Progress::Blocked(blocking))]
    }

    /// End the observation.
    fn finish(&mut self, outcome: Outcome) -> Vec<Effect> {
        self.phase = Phase::Done;
        vec![Effect::Finish(outcome)]
    }
}

/// What identifies one piece of evidence between reads, whatever its
/// state: its name, its mechanism, and the app it is bound to.
type EvidenceId = (String, CheckKind, Option<u64>);

/// A verdict awaiting confirmation, with the subject it was proposed about.
///
/// A second read confirms the first only when it judges the same evidence
/// against the same base. Under `--required` the evidence is what the
/// policy selects, so a policy that changes between the two reads changes
/// the subject, and the new one is confirmed by a read of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    /// Verdict the next read must reproduce.
    verdict: Verdict,
    /// Base the confirming read must still report.
    base: Base,
    /// The evidence the confirming read must judge, in a canonical order.
    evidence: Vec<EvidenceId>,
    /// The requirements the confirming read must have selected it by. A
    /// requirement can change without changing what it selects, as when it
    /// becomes bound to the app that was reporting anyway.
    requirements: Option<Vec<Requirement>>,
}

impl Candidate {
    /// The candidate that `snapshot` proposes for `verdict`.
    fn proposed_by(snapshot: &Snapshot, verdict: Verdict) -> Self {
        let mut evidence: Vec<EvidenceId> = snapshot
            .checks
            .iter()
            .map(|check| (check.name.clone(), check.kind, check.app_id))
            .collect();
        evidence.sort();
        Self {
            verdict,
            base: snapshot.base.clone(),
            evidence,
            requirements: snapshot.requirements.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
