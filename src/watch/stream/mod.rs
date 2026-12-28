//! The GitHub Event Streams adapter.
//!
//! An event stream tells a watch that something about a pull request
//! changed, so that it can read sooner than its next poll. Nothing an event
//! says is evidence: every verdict still comes from a snapshot.
//!
//! The protocol is a preview. It is confined to this module so that a
//! change to it cannot alter what `vk watch` prints.

mod listener;
mod parser;
mod subscription;

use std::future::{Future, pending, poll_fn};
use std::pin::pin;

use tokio::sync::mpsc;

use super::observe::Hints;
use super::reducer::StreamSignal;

pub(crate) use listener::Listener;

/// Signals a listener may have waiting for the driver. Events are rare and
/// the driver drains them at once, so a small bound is never reached in
/// practice; if it is, the listener waits instead of dropping one.
const SIGNAL_BACKLOG: usize = 16;

/// The listener's end of the connection to the driver.
pub(crate) type Signals = mpsc::Sender<StreamSignal>;

/// The driver's end of the connection to a listener.
pub(crate) struct ListenerHints(mpsc::Receiver<StreamSignal>);

/// Connect a listener to the driver.
pub(crate) fn connection() -> (Signals, ListenerHints) {
    let (sender, receiver) = mpsc::channel(SIGNAL_BACKLOG);
    (sender, ListenerHints(receiver))
}

/// Run `main` to completion while `side` makes progress beside it.
///
/// Both run in the caller's task. `side` is dropped, wherever it stands,
/// when `main` finishes; if `side` finishes first, `main` simply carries on.
pub(crate) async fn beside<T>(main: impl Future<Output = T>, side: impl Future<Output = ()>) -> T {
    let mut main_future = pin!(main);
    let mut side_future = pin!(side);
    let mut is_side_running = true;
    poll_fn(|context| {
        if is_side_running && side_future.as_mut().poll(context).is_ready() {
            is_side_running = false;
        }
        main_future.as_mut().poll(context)
    })
    .await
}

impl Hints for ListenerHints {
    async fn next(&mut self) -> StreamSignal {
        match self.0.recv().await {
            Some(signal) => signal,
            // The listener gave up, and said so in its last signal.
            None => pending().await,
        }
    }
}
