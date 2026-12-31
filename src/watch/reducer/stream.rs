//! How the observation reacts to its event stream.
//!
//! The stream never supplies evidence. It decides three things only: when
//! the first read happens (after the stream has said whether it is
//! attached), whether a read in flight can still be trusted (not if an event
//! or an attachment overtook it), and how long the pause between routine
//! reads is.

use super::types::{
    Cadence, Effect, Outcome, Progress, Stop, StreamLoss, StreamPolicy, StreamSignal, Transport,
};
use super::{Phase, WatchState};
use crate::watch::snapshot::{CheckKind, CheckRecord, Completeness};

/// What is known of the event stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct StreamState {
    /// Whether a stream is wanted, and whether it is required.
    policy: Option<Requirement>,
    /// The last word from the adapter, once it has spoken.
    status: Option<Result<(), StreamLoss>>,
    /// Successful attachments including the initial connection.
    attachments: u32,
    /// The transport last reported, so that only changes are reported.
    reported: Option<(Transport, Option<StreamLoss>)>,
}

/// How much the observation depends on a stream it wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Requirement {
    /// Polling is an acceptable substitute.
    Preferred,
    /// The observation ends without a stream.
    Required,
}

impl WatchState {
    /// Last announced mode and total stream attachments for result provenance.
    pub(crate) fn transport_summary(&self) -> (Transport, u32) {
        (
            self.stream
                .reported
                .map_or(Transport::Poll, |(mode, _)| mode),
            self.stream.attachments,
        )
    }

    /// Return a fallback only on entry to polling. A changed loss reason
    /// alone must not increment the counter a second time.
    pub(crate) fn step_with_fallback(
        &mut self,
        input: super::Input,
    ) -> (Vec<Effect>, Option<(StreamLoss, u32)>) {
        let previous = self.stream.reported;
        let effects = self.step(input);
        let fallback = match (previous, self.stream.reported) {
            (Some((Transport::Poll, _)), _) => None,
            (_, Some((Transport::Poll, Some(loss)))) => Some((loss, self.stream.attachments)),
            _ => None,
        };
        (effects, fallback)
    }

    /// Use an event stream as `policy` says.
    pub(crate) const fn with_stream(mut self, policy: StreamPolicy) -> Self {
        self.stream.policy = match policy {
            StreamPolicy::Off => None,
            StreamPolicy::Preferred => Some(Requirement::Preferred),
            StreamPolicy::Required => Some(Requirement::Required),
        };
        self
    }

    /// Begin: read at once when polling, otherwise wait for the stream to
    /// say whether it is attached, so that no change falls between the
    /// first read and the attachment.
    pub(super) fn start(&mut self) -> Vec<Effect> {
        if self.stream.policy.is_none() {
            return vec![self.fetch(None)];
        }
        self.phase = Phase::Attaching;
        Vec::new()
    }

    /// Apply one signal from the event stream adapter.
    pub(super) fn on_stream(&mut self, signal: StreamSignal) -> Vec<Effect> {
        let Some(requirement) = self.stream.policy else {
            return Vec::new();
        };
        if self.phase == Phase::Idle {
            return Vec::new();
        }
        match signal {
            StreamSignal::Hint => self.invalidate(),
            StreamSignal::Attached => {
                self.stream.attachments = self.stream.attachments.saturating_add(1);
                self.stream_became(Ok(()))
            }
            StreamSignal::Unavailable(loss) if requirement == Requirement::Required => {
                self.finish(Outcome::Stopped(Stop::StreamUnavailable(loss)))
            }
            StreamSignal::Detached(loss) | StreamSignal::Unavailable(loss) => {
                self.stream_became(Err(loss))
            }
        }
    }

    /// Something changed: read now, or distrust the read in flight.
    fn invalidate(&mut self) -> Vec<Effect> {
        match self.phase {
            Phase::Waiting => vec![self.fetch(None)],
            Phase::Fetching { .. } => {
                self.is_overtaken = true;
                Vec::new()
            }
            // Before the first read there is nothing to invalidate.
            Phase::Idle | Phase::Attaching | Phase::Done => Vec::new(),
        }
    }

    /// Record that the stream attached or was lost.
    ///
    /// Either way the state must be read again: an attachment says nothing
    /// about what happened before it, and a loss ends the long pause that
    /// relied on the stream.
    fn stream_became(&mut self, status: Result<(), StreamLoss>) -> Vec<Effect> {
        let is_first_word = self.phase == Phase::Attaching;
        if self.stream.status == Some(status) && !is_first_word {
            return Vec::new();
        }
        self.stream.status = Some(status);
        let mut effects = self.report_transport();
        if is_first_word {
            effects.push(self.fetch(None));
        } else {
            effects.extend(self.invalidate());
        }
        effects
    }

    /// How changes are learned of now, and why when that is by polling.
    fn transport(&self) -> (Transport, Option<StreamLoss>) {
        match self.stream.status {
            Some(Ok(())) if self.has_uncovered_checks() => (Transport::Hybrid, None),
            Some(Ok(())) => (Transport::Sse, None),
            Some(Err(loss)) => (Transport::Poll, Some(loss)),
            None => (Transport::Poll, None),
        }
    }

    /// Whether the last read leaves room for checks that no event announces.
    ///
    /// Commit statuses have no event, and a required check that nothing has
    /// reported yet may turn out to be one. A partial collection, or no read
    /// at all, says nothing either way, so an attached stream is not trusted
    /// blindly.
    fn has_uncovered_checks(&self) -> bool {
        self.last.as_ref().is_none_or(|snapshot| {
            let has_unannounced = |check: &CheckRecord| !matches!(check.kind, CheckKind::CheckRun);
            snapshot.completeness != Completeness::Complete
                || snapshot.checks().iter().any(has_unannounced)
        })
    }

    /// Report the transport when it differs from the one last reported.
    ///
    /// An attached stream is not reported until a read has shown whether it
    /// covers every check, so that a reader is not told one thing and then
    /// another a moment later.
    pub(super) fn report_transport(&mut self) -> Vec<Effect> {
        let is_undecided = match self.stream.status {
            None => true,
            Some(Ok(())) => self.last.is_none(),
            Some(Err(_)) => false,
        };
        if self.stream.policy.is_none() || is_undecided {
            return Vec::new();
        }
        let (mode, reason) = self.transport();
        if self.stream.reported == Some((mode, reason)) {
            return Vec::new();
        }
        self.stream.reported = Some((mode, reason));
        vec![Effect::Report(Progress::Transport { mode, reason })]
    }

    /// The pause before the next routine read.
    pub(super) fn cadence(&self) -> Cadence {
        match self.transport().0 {
            Transport::Sse => Cadence::Safety,
            Transport::Poll | Transport::Hybrid => Cadence::Routine,
        }
    }
}
