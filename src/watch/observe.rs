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

use super::reducer::{
    Cadence, Effect, FetchFailure, HeadPolicy, Input, Outcome, Progress, StreamPolicy,
    StreamSignal, Ticket, Transport, WatchState,
};
use super::snapshot::{Snapshot, SnapshotSource};
use super::telemetry;
use crate::github_app::clock::Clock;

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

/// What the driver draws on while observing.
pub(crate) struct Feeds<'a, S, G, C> {
    /// Where snapshots are read from.
    pub(crate) source: &'a S,
    /// Signals from the event stream, if one is attached.
    pub(crate) hints: &'a mut G,
    /// Time source, for pauses and the deadline.
    pub(crate) clock: &'a C,
}

/// The driver's mutable state while it carries out the reducer's effects.
struct Driver<'a, S, C> {
    /// Bounds of this observation.
    limits: Limits,
    /// Where snapshots are read from.
    source: &'a S,
    /// Time source.
    clock: &'a C,
    /// Where progress is shown.
    sink: &'a mut dyn ProgressSink,
    /// The state machine being driven.
    state: WatchState,
    /// Transport most recently reported.
    transport: Transport,
    /// Times the event stream attached, counting the first.
    attachments: u32,
    /// Whether the transport last reported was polling.
    is_polling: bool,
    /// The snapshot request in flight, if any.
    read: Option<Read<'a>>,
    /// Monotonic time at which the pause under way ends.
    tick_at: Option<Duration>,
    /// Effects still to be carried out.
    queue: VecDeque<Effect>,
}

impl<'a, S: SnapshotSource, C: Clock> Driver<'a, S, C> {
    /// Start the state machine and queue its first effects.
    fn start(limits: Limits, source: &'a S, clock: &'a C, sink: &'a mut dyn ProgressSink) -> Self {
        let mut state = WatchState::new(limits.head_policy.clone())
            .expecting_attempt(limits.expected_attempt)
            .with_stream(limits.stream);
        let queue = state.step(Input::Start).into();
        Self {
            limits,
            source,
            clock,
            sink,
            state,
            transport: Transport::Poll,
            attachments: 0,
            is_polling: false,
            read: None,
            tick_at: None,
            queue,
        }
    }

    /// Carry out queued effects until the queue is empty or one finishes
    /// the observation.
    fn run_queue(&mut self) -> Option<Observation> {
        while let Some(effect) = self.queue.pop_front() {
            if let Some(observation) = self.apply(effect) {
                return Some(observation);
            }
        }
        None
    }

    /// Carry out one effect; only `Finish` yields an observation.
    fn apply(&mut self, effect: Effect) -> Option<Observation> {
        match effect {
            Effect::Finish(outcome) => {
                return Some(Observation {
                    outcome,
                    transport: self.transport,
                    reconnects: self.attachments.saturating_sub(1),
                });
            }
            Effect::Report(progress) => self.report(&progress),
            Effect::Fetch { ticket, .. } => {
                self.tick_at = None;
                self.read = Some((ticket, Box::pin(self.source.fetch())));
            }
            Effect::Wait(cadence) => {
                self.read = None;
                self.tick_at =
                    Some(self.clock.elapsed() + pause(&self.limits, cadence, self.clock));
            }
        }
        None
    }

    /// Show `progress`, remembering a change of transport.
    ///
    /// The reducer reports each change once, so a change to polling after a
    /// stream loss is counted here; a required stream that cannot be had
    /// ends the watch instead and reports none.
    fn report(&mut self, progress: &Progress) {
        if let Progress::Transport { mode, reason } = progress {
            let is_polling = *mode == Transport::Poll;
            if let (true, false, Some(loss)) = (is_polling, self.is_polling, reason) {
                telemetry::record_stream_fallback(*loss, self.attachments);
            }
            self.is_polling = is_polling;
            self.transport = *mode;
        }
        if self.sink.report(progress).is_err() {
            // Nobody is reading any more, so stop spending requests; this
            // supersedes the rest of the batch.
            self.cancel();
        }
    }

    /// Replace the queue with what the reducer does on cancellation.
    ///
    /// A reducer that has already finished does nothing, and its `Finish`
    /// is still in the queue: that is kept, or the observation never ends.
    fn cancel(&mut self) {
        let stop = self.state.step(Input::Cancelled);
        if stop.is_empty() {
            self.queue
                .retain(|effect| matches!(effect, Effect::Finish(_)));
        } else {
            self.queue = stop.into();
        }
    }

    /// Let the sink note that the driver is about to wait, cancelling if
    /// the sink can no longer be written to. Returns whether it did.
    fn is_cancelled_by_idle_sink(&mut self) -> bool {
        let is_closed = self.sink.idle(self.clock.elapsed()).is_err();
        if is_closed {
            self.cancel();
        }
        is_closed
    }

    /// When the driver must wake even if nothing else happens.
    fn wait(&self) -> Wait<'a, C> {
        Wait {
            clock: self.clock,
            deadline: self.limits.deadline,
            tick_at: self.tick_at,
        }
    }

    /// Feed the reducer `input` and queue the effects it asks for.
    fn feed(&mut self, input: Input) {
        if matches!(input, Input::TickElapsed) {
            self.tick_at = None;
        }
        let signal = match &input {
            Input::Stream(signal) => Some(*signal),
            _ => None,
        };
        if let Some(signal) = signal {
            telemetry::record_stream_signal(signal);
        }
        self.attachments += u32::from(signal == Some(StreamSignal::Attached));
        let effects = self.state.step(input);
        self.queue = effects.into();
    }
}

/// Observe until a verdict, a stop condition, the deadline, or cancellation.
pub(crate) async fn observe<S, G, C, F>(
    limits: Limits,
    feeds: Feeds<'_, S, G, C>,
    mut cancel: Pin<&mut F>,
    sink: &mut dyn ProgressSink,
) -> Observation
where
    S: SnapshotSource,
    G: Hints,
    C: Clock,
    F: Future<Output = ()>,
{
    let Feeds {
        source,
        hints,
        clock,
    } = feeds;
    let deadline = limits.deadline;
    let mut driver = Driver::start(limits, source, clock, sink);
    loop {
        if let Some(observation) = driver.run_queue() {
            return observation;
        }
        if driver.is_cancelled_by_idle_sink() {
            continue;
        }
        let woke = driver
            .wait()
            .until_something_happens(&mut driver.read, hints, cancel.as_mut())
            .await;
        let is_past_deadline = clock.elapsed() >= deadline;
        if let Some(input) = input_from(woke, &mut driver.read, is_past_deadline) {
            driver.feed(input);
        }
    }
}

/// Turn what woke the driver into the reducer's next input.
///
/// A finished read without a read in flight cannot happen and yields
/// nothing. A read that finishes after the deadline is too late: the watch
/// promises no verdict once its time is up.
fn input_from(woke: Woke, read: &mut Option<Read<'_>>, is_past_deadline: bool) -> Option<Input> {
    match woke {
        Woke::Cancelled => Some(Input::Cancelled),
        Woke::Signal(signal) => Some(Input::Stream(signal)),
        Woke::Read(_) | Woke::Timer if is_past_deadline => Some(Input::DeadlineExpired),
        Woke::Read(result) => {
            let (ticket, _) = read.take()?;
            Some(match result {
                Ok(snapshot) => Input::Snapshot { ticket, snapshot },
                Err(failure) => Input::FetchFailed { ticket, failure },
            })
        }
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
struct Wait<'a, C> {
    /// Time source.
    clock: &'a C,
    /// Monotonic time at which the deadline expires.
    deadline: Duration,
    /// Monotonic time at which the pause under way ends, if one is.
    tick_at: Option<Duration>,
}

impl<C: Clock> Wait<'_, C> {
    /// Wait for cancellation, the read in flight, a stream signal, the end
    /// of the pause, or the deadline, whichever is first.
    async fn until_something_happens<G, F>(
        &self,
        read: &mut Option<Read<'_>>,
        hints: &mut G,
        cancel: Pin<&mut F>,
    ) -> Woke
    where
        G: Hints,
        F: Future<Output = ()>,
    {
        let wake_at = self
            .tick_at
            .map_or(self.deadline, |at| at.min(self.deadline));
        let remaining = wake_at.saturating_sub(self.clock.elapsed());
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
            // A signal goes first: one that is already waiting overtook the
            // read, whose evidence must not be trusted ahead of it.
            signal = hints.next() => Woke::Signal(signal),
            result = finished_read => Woke::Read(result),
            () = self.clock.sleep(remaining) => Woke::Timer,
        }
    }
}

#[cfg(test)]
#[path = "observe_tests.rs"]
mod tests;
