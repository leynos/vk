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
//! - nothing happens after the observation has finished.

mod types;

use types::Candidate;
pub(crate) use types::{
    Blocking, Effect, FetchFailure, HeadPolicy, Input, Outcome, Progress, Purpose, Stop, Ticket,
    Verdict,
};

use super::snapshot::{Completeness, Counts, PrState, Snapshot, check_changes};
use super::verdict::{Evaluation, evaluate};

/// Where the observation stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    /// Not yet started.
    Idle,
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
    /// What currently prevents a verdict.
    blocking: Blocking,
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
            blocking: Blocking::Starting,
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
                    last: self.last.take(),
                    blocking: self.blocking,
                };
                self.finish(Outcome::Stopped(stop))
            }
            (Phase::Idle, Input::Start) | (Phase::Waiting, Input::TickElapsed) => {
                vec![self.fetch(None)]
            }
            (
                Phase::Fetching { ticket, candidate },
                Input::Snapshot {
                    ticket: answered,
                    snapshot,
                },
            ) if *ticket == answered => {
                let candidate = candidate.clone();
                self.accept(snapshot, candidate)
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
        let mut effects = Vec::new();
        if let Some(stop) = self.bind_attempt(snapshot.attempt) {
            return self.finish(Outcome::Stopped(stop));
        }
        let candidate = match self.bind(&snapshot.head_sha) {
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
        let changes = self
            .last
            .as_ref()
            .map(|last| check_changes(last.reported(), snapshot.reported()));
        if changes.as_ref().is_none_or(|changes| !changes.is_empty()) {
            effects.push(Effect::Report(Progress::Checks {
                counts: Counts::of(snapshot.reported()),
                changes: changes.unwrap_or_default(),
            }));
        }
        let snapshot = Box::new(snapshot);
        self.last = Some(snapshot.clone());
        effects.extend(self.decide(snapshot, candidate.as_ref()));
        effects
    }

    /// Bind the observation to the attempt a workflow run snapshot reports.
    ///
    /// A run that has been re-run is a different execution of the same
    /// commit; it is never followed silently.
    fn bind_attempt(&mut self, found: Option<u64>) -> Option<Stop> {
        let found = found?;
        let pinned = *self.pinned_attempt.get_or_insert(found);
        (pinned != found).then_some(Stop::AttemptSuperseded { pinned, found })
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
        let proposal = Candidate {
            verdict,
            base: snapshot.base.clone(),
        };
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
        match failure {
            FetchFailure::Transient => self.wait(Blocking::UpstreamUnavailable),
            FetchFailure::Deferred(reason) => self.wait(Blocking::Deferred(reason)),
            FetchFailure::AccessDenied => self.finish(Outcome::Stopped(Stop::AccessDenied)),
            FetchFailure::Protocol => self.finish(Outcome::Stopped(Stop::Protocol)),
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
        effects.push(Effect::Wait);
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

#[cfg(test)]
mod tests;
