//! Drive the observation state machine against real adapters.
//!
//! The driver carries out the effects the reducer asks for — fetch a
//! snapshot, pace, report progress — and feeds the results back. It owns the
//! deadline and cancellation, and decides nothing about CI itself.

use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::time::Duration;

use super::clock::Clock;
use super::reducer::{Effect, HeadPolicy, Input, Outcome, Progress, Stop, WatchState};
use super::snapshot::SnapshotSource;

/// Receives progress worth showing while observation continues.
pub(crate) trait ProgressSink {
    /// Present one change.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the output cannot be written; the driver
    /// then cancels the observation.
    fn report(&mut self, progress: &Progress) -> io::Result<()>;
}

/// Bounds of one observation.
#[derive(Debug, Clone)]
pub(crate) struct Limits {
    /// What to do when the pull request head moves.
    pub(crate) head_policy: HeadPolicy,
    /// Attempt a workflow run must already be on, when the target names one.
    pub(crate) expected_attempt: Option<u64>,
    /// Monotonic clock reading at which the deadline expires.
    pub(crate) deadline: Duration,
    /// Shortest pause between routine snapshots.
    pub(crate) poll_min: Duration,
    /// Longest pause between routine snapshots.
    pub(crate) poll_max: Duration,
}

/// Observe until a verdict, a stop condition, the deadline, or cancellation.
pub(crate) async fn observe<S, C, F>(
    limits: Limits,
    source: &S,
    clock: &C,
    mut cancel: Pin<&mut F>,
    sink: &mut dyn ProgressSink,
) -> Outcome
where
    S: SnapshotSource,
    C: Clock,
    F: Future<Output = ()>,
{
    let mut state =
        WatchState::new(limits.head_policy.clone()).expecting_attempt(limits.expected_attempt);
    let mut queue: VecDeque<Effect> = state.step(Input::Start).into();
    while let Some(effect) = queue.pop_front() {
        let input = match effect {
            Effect::Finish(outcome) => return outcome,
            Effect::Report(progress) => match sink.report(&progress) {
                Ok(()) => continue,
                // Nobody is reading any more, so stop spending requests.
                Err(_) => Input::Cancelled,
            },
            Effect::Fetch { ticket, .. } => {
                let remaining = limits.deadline.saturating_sub(clock.elapsed());
                if remaining.is_zero() {
                    Input::DeadlineExpired
                } else {
                    tokio::select! {
                        biased;
                        () = cancel.as_mut() => Input::Cancelled,
                        result = source.fetch() => match result {
                            Ok(snapshot) => Input::Snapshot { ticket, snapshot },
                            Err(failure) => Input::FetchFailed { ticket, failure },
                        },
                        () = clock.sleep(remaining) => Input::DeadlineExpired,
                    }
                }
            }
            Effect::Wait => pace(&limits, clock, cancel.as_mut()).await,
        };
        // An input produced part-way through a batch supersedes the rest.
        queue.clear();
        queue.extend(state.step(input));
    }
    // The reducer always ends a batch with a fetch, a wait, or a finish, so
    // the queue cannot drain while the observation is live.
    Outcome::Stopped(Stop::Interrupted)
}

/// Pause before the next routine snapshot, without outliving the deadline.
async fn pace<C, F>(limits: &Limits, clock: &C, cancel: Pin<&mut F>) -> Input
where
    C: Clock,
    F: Future<Output = ()>,
{
    let remaining = limits.deadline.saturating_sub(clock.elapsed());
    let pause = clock
        .jitter(limits.poll_min, limits.poll_max)
        .min(remaining);
    tokio::select! {
        biased;
        () = cancel => return Input::Cancelled,
        () = clock.sleep(pause) => {}
    }
    if clock.elapsed() >= limits.deadline {
        Input::DeadlineExpired
    } else {
        Input::TickElapsed
    }
}

#[cfg(test)]
#[path = "observe_tests.rs"]
mod tests;
