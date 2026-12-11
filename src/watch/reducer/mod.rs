//! The observation state machine.
//!
//! [`WatchState::step`] consumes one [`Input`] and returns the [`Effect`]s
//! the driver must carry out. It performs no I/O and reads no clock, so the
//! sequencing rules that protect a verdict are tested without a network:
//!
//! - a verdict is published only from a complete snapshot fetched as a
//!   verification, after an earlier complete snapshot proposed the same
//!   verdict, for the pinned head;
//! - a response to a request that is no longer awaited changes nothing;
//! - nothing happens after the observation has finished.

mod types;

pub(crate) use types::{
    Blocking, Effect, FetchFailure, Input, Outcome, Progress, Purpose, Stop, Ticket, Verdict,
};

use super::snapshot::{Completeness, Counts, PrState, Snapshot};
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
        /// Verdict the request is confirming, for a verification.
        candidate: Option<Verdict>,
    },
    /// Pacing before the next routine snapshot.
    Waiting,
    /// Finished; every later input is ignored.
    Done,
}

/// State of one observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchState {
    /// Head the observation is pinned to, once known.
    pinned_head: Option<String>,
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
    /// Create the state for an observation, optionally pinned to a head.
    pub(crate) const fn new(expected_head: Option<String>) -> Self {
        Self {
            pinned_head: expected_head,
            next_ticket: 0,
            phase: Phase::Idle,
            last: None,
            blocking: Blocking::Starting,
        }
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
                let candidate = *candidate;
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
    fn accept(&mut self, snapshot: Snapshot, candidate: Option<Verdict>) -> Vec<Effect> {
        let mut effects = Vec::new();
        match &self.pinned_head {
            Some(pinned) if *pinned != snapshot.head_sha => {
                let stop = Stop::Superseded {
                    pinned: pinned.clone(),
                    found: snapshot.head_sha,
                };
                return self.finish(Outcome::Stopped(stop));
            }
            Some(_) => {}
            None => self.pinned_head = Some(snapshot.head_sha.clone()),
        }
        if self.last.is_none() {
            effects.push(Effect::Report(Progress::Pinned {
                head_sha: snapshot.head_sha.clone(),
            }));
        }
        let counts = Counts::of(&snapshot.checks);
        let has_new_counts = self
            .last
            .as_ref()
            .is_none_or(|last| Counts::of(&last.checks) != counts);
        if has_new_counts {
            effects.push(Effect::Report(Progress::Counts(counts)));
        }
        let snapshot = Box::new(snapshot);
        self.last = Some(snapshot.clone());
        effects.extend(self.decide(snapshot, candidate));
        effects
    }

    /// Decide what an accepted snapshot means for the observation.
    fn decide(&mut self, snapshot: Box<Snapshot>, candidate: Option<Verdict>) -> Vec<Effect> {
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
        if candidate == Some(verdict) {
            return self.finish(Outcome::Completed { verdict, snapshot });
        }
        let mut effects = self.block(Blocking::Verifying);
        effects.push(self.fetch(Some(verdict)));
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
            FetchFailure::AccessDenied => self.finish(Outcome::Stopped(Stop::AccessDenied)),
            FetchFailure::Protocol => self.finish(Outcome::Stopped(Stop::Protocol)),
        }
    }

    /// Issue a snapshot request, as a verification when `candidate` is set.
    fn fetch(&mut self, candidate: Option<Verdict>) -> Effect {
        let ticket = Ticket(self.next_ticket);
        self.next_ticket += 1;
        self.phase = Phase::Fetching { ticket, candidate };
        let purpose = if candidate.is_some() {
            Purpose::Verification
        } else {
            Purpose::Routine
        };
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
