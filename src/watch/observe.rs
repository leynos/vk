//! Drive the observation state machine against real adapters.
//!
//! The driver carries out the effects the reducer asks for — fetch a
//! snapshot, pace, report progress — and feeds the results back. While a
//! read or a pause is under way it also listens for signals from the event
//! stream. It owns the deadline and cancellation, and decides nothing about
//! CI itself.

use std::collections::VecDeque;
use std::future::{Future, pending};
use std::io;
use std::pin::Pin;
use std::time::Duration;

use super::clock::Clock;
use super::reducer::{
    Cadence, Effect, FetchFailure, HeadPolicy, Input, Outcome, Progress, StreamPolicy,
    StreamSignal, Ticket, Transport, WatchState,
};
use super::snapshot::{Snapshot, SnapshotSource};

/// Shortest pause between safety reads while an event stream is attached.
pub(crate) const SAFETY_MIN: Duration = Duration::from_secs(240);
/// Longest pause between safety reads while an event stream is attached.
const SAFETY_MAX: Duration = Duration::from_secs(360);

/// Receives progress worth showing while observation continues.
pub(crate) trait ProgressSink {
    /// Present one change.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the output cannot be written; the driver
    /// then cancels the observation.
    fn report(&mut self, progress: &Progress) -> io::Result<()>;

    /// Note that the driver is about to wait, `elapsed` into the watch. A
    /// sink that has been silent for long may say that the watch is alive.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the output cannot be written; the driver
    /// then cancels the observation.
    fn idle(&mut self, _elapsed: Duration) -> io::Result<()> {
        Ok(())
    }
}

/// Signals from an event stream, for the driver to pass to the reducer.
pub(crate) trait Hints {
    /// Wait for the next signal.
    ///
    /// The driver drops this future whenever something else happens first,
    /// so an implementation must not lose a signal when dropped mid-wait.
    async fn next(&mut self) -> StreamSignal;
}

/// The hints of an observation that only polls: there are none.
pub(crate) struct NoHints;

impl Hints for NoHints {
    async fn next(&mut self) -> StreamSignal {
        pending().await
    }
}

/// Bounds of one observation.
#[derive(Debug, Clone)]
pub(crate) struct Limits {
    /// What to do when the pull request head moves.
    pub(crate) head_policy: HeadPolicy,
    /// Attempt a workflow run must already be on, when the target names one.
    pub(crate) expected_attempt: Option<u64>,
    /// Whether an event stream is used.
    pub(crate) stream: StreamPolicy,
    /// Monotonic clock reading at which the deadline expires.
    pub(crate) deadline: Duration,
    /// Shortest pause between routine snapshots.
    pub(crate) poll_min: Duration,
    /// Longest pause between routine snapshots.
    pub(crate) poll_max: Duration,
}

/// How an observation ended and how it was learning of changes.
#[derive(Debug)]
pub(crate) struct Observation {
    /// The verdict, or why there is none.
    pub(crate) outcome: Outcome,
    /// Transport in use when the observation ended.
    pub(crate) transport: Transport,
    /// Times the event stream was attached again after its first attachment.
    pub(crate) reconnects: u32,
}

/// A snapshot request in flight.
type Read<'a> = (
    Ticket,
    Pin<Box<dyn Future<Output = Result<Snapshot, FetchFailure>> + 'a>>,
);

/// What ended one wait of the driver.
enum Woke {
    /// The caller cancelled.
    Cancelled,
    /// The read in flight finished.
    Read(Result<Snapshot, FetchFailure>),
    /// The event stream said something.
    Signal(StreamSignal),
    /// The pause or the deadline ran out.
    Timer,
}

/// Observe until a verdict, a stop condition, the deadline, or cancellation.
pub(crate) async fn observe<S, G, C, F>(
    limits: Limits,
    source: &S,
    hints: &mut G,
    clock: &C,
    mut cancel: Pin<&mut F>,
    sink: &mut dyn ProgressSink,
) -> Observation
where
    S: SnapshotSource,
    G: Hints,
    C: Clock,
    F: Future<Output = ()>,
{
    let mut state = WatchState::new(limits.head_policy.clone())
        .expecting_attempt(limits.expected_attempt)
        .with_stream(limits.stream);
    let mut transport = Transport::Poll;
    let mut attachments: u32 = 0;
    let mut read: Option<Read<'_>> = None;
    // Monotonic time at which the pause under way ends.
    let mut tick_at: Option<Duration> = None;
    let mut queue: VecDeque<Effect> = state.step(Input::Start).into();
    loop {
        while let Some(effect) = queue.pop_front() {
            match effect {
                Effect::Finish(outcome) => {
                    return Observation {
                        outcome,
                        transport,
                        reconnects: attachments.saturating_sub(1),
                    };
                }
                Effect::Report(progress) => {
                    if let Progress::Transport { mode, .. } = progress {
                        transport = mode;
                    }
                    if sink.report(&progress).is_err() {
                        // Nobody is reading any more, so stop spending
                        // requests; this supersedes the rest of the batch.
                        queue = state.step(Input::Cancelled).into();
                    }
                }
                Effect::Fetch { ticket, .. } => {
                    tick_at = None;
                    read = Some((ticket, Box::pin(source.fetch())));
                }
                Effect::Wait(cadence) => {
                    read = None;
                    tick_at = Some(clock.elapsed() + pause(&limits, cadence, clock));
                }
            }
        }
        if sink.idle(clock.elapsed()).is_err() {
            queue = state.step(Input::Cancelled).into();
            continue;
        }
        let wait = Wait {
            deadline: limits.deadline,
            tick_at,
        };
        let woke = wait
            .until_something_happens(&mut read, hints, clock, cancel.as_mut())
            .await;
        let is_past_deadline = clock.elapsed() >= limits.deadline;
        let Some(input) = input_from(woke, &mut read, is_past_deadline) else {
            continue;
        };
        if matches!(input, Input::TickElapsed) {
            tick_at = None;
        }
        attachments += u32::from(matches!(input, Input::Stream(StreamSignal::Attached)));
        queue = state.step(input).into();
    }
}

/// Turn what woke the driver into the reducer's next input.
///
/// A finished read without a read in flight cannot happen and yields
/// nothing.
fn input_from(woke: Woke, read: &mut Option<Read<'_>>, is_past_deadline: bool) -> Option<Input> {
    match woke {
        Woke::Cancelled => Some(Input::Cancelled),
        Woke::Signal(signal) => Some(Input::Stream(signal)),
        Woke::Read(result) => {
            let (ticket, _) = read.take()?;
            Some(match result {
                Ok(snapshot) => Input::Snapshot { ticket, snapshot },
                Err(failure) => Input::FetchFailed { ticket, failure },
            })
        }
        Woke::Timer if is_past_deadline => Some(Input::DeadlineExpired),
        Woke::Timer => Some(Input::TickElapsed),
    }
}

/// The pause before the next routine read at `cadence`.
fn pause<C: Clock>(limits: &Limits, cadence: Cadence, clock: &C) -> Duration {
    match cadence {
        Cadence::Routine => clock.jitter(limits.poll_min, limits.poll_max),
        Cadence::Safety => clock.jitter(SAFETY_MIN, SAFETY_MAX),
    }
}

/// When the driver must wake even if nothing else happens.
struct Wait {
    /// Monotonic time at which the deadline expires.
    deadline: Duration,
    /// Monotonic time at which the pause under way ends, if one is.
    tick_at: Option<Duration>,
}

impl Wait {
    /// Wait for cancellation, the read in flight, a stream signal, the end
    /// of the pause, or the deadline, whichever is first.
    async fn until_something_happens<G, C, F>(
        &self,
        read: &mut Option<Read<'_>>,
        hints: &mut G,
        clock: &C,
        cancel: Pin<&mut F>,
    ) -> Woke
    where
        G: Hints,
        C: Clock,
        F: Future<Output = ()>,
    {
        let wake_at = self
            .tick_at
            .map_or(self.deadline, |at| at.min(self.deadline));
        let remaining = wake_at.saturating_sub(clock.elapsed());
        if remaining.is_zero() {
            return Woke::Timer;
        }
        let finished_read = async {
            match read.as_mut() {
                Some((_, in_flight)) => in_flight.await,
                None => pending().await,
            }
        };
        tokio::select! {
            biased;
            () = cancel => Woke::Cancelled,
            result = finished_read => Woke::Read(result),
            signal = hints.next() => Woke::Signal(signal),
            () = clock.sleep(remaining) => Woke::Timer,
        }
    }
}

#[cfg(test)]
#[path = "observe_tests.rs"]
mod tests;
