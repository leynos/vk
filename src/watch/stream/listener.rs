//! Keep an event stream attached and pass on what it says.
//!
//! The listener runs beside the observation, in the same task. It tells the
//! driver three things: that the stream is attached, that it is not (and
//! whether it is still trying), and that an event arrived. It never reads an
//! event's payload for meaning.

use std::time::Duration;

use http::Response;
use hyper::body::Bytes;
use serde::Deserialize;

use super::Signals;
use super::parser::{Item, Parser};
use super::subscription::{Refusal, SubscriptionId, refusal, subscribe};
use crate::watch::api::ApiClient;
use crate::watch::auth::TokenProvider;
use crate::watch::budget::StreamCapability;
use crate::watch::clock::Clock;
use crate::watch::http::{Chunks, HttpPort, Opened, StreamPort};
use crate::watch::reducer::{FetchFailure, StreamLoss, StreamSignal};
use crate::watch::snapshot::Tokens;

/// The server's last frame on a stream it is closing.
const END_EVENT: &str = "github.stream.end";
/// Silence after which a stream is taken to be dead. The server sends a
/// heartbeat at least every fifteen seconds.
const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
/// First pause before attaching again.
const MIN_BACKOFF: Duration = Duration::from_secs(1);
/// Longest pause before attaching again, unless GitHub asks for longer.
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// How one attempt to listen ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// No stream can be had.
    Final(StreamLoss),
    /// Try again after a pause.
    Retry {
        /// Why there is no stream for now.
        loss: StreamLoss,
        /// The pause GitHub asked for, when it asked for one.
        after: Option<Duration>,
        /// Whether the stream delivered anything, which shows it worked.
        was_alive: bool,
    },
    /// The subscription is gone; create it again.
    Resubscribe {
        /// Whether the stream delivered anything before it ended.
        was_alive: bool,
    },
}

impl From<Refusal> for Ended {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Final(loss) => Self::Final(loss),
            Refusal::Retry { loss, after } => Self::Retry {
                loss,
                after,
                was_alive: false,
            },
        }
    }
}

/// The payload of the server's closing frame.
#[derive(Debug, Default, Deserialize)]
struct StreamEnd {
    /// What the client should do.
    #[serde(default)]
    outcome: String,
    /// Why, when the server says.
    #[serde(default)]
    reason: String,
}

/// What to do about the server's closing frame.
///
/// `was_alive` says whether anything preceded the frame. A stream that
/// opens only to close has not shown that it works.
fn after_end(data: &str, was_alive: bool) -> Ended {
    let end: StreamEnd = serde_json::from_str(data).unwrap_or_default();
    match (end.outcome.as_str(), end.reason.as_str()) {
        ("reconnect", _) => Ended::Retry {
            loss: StreamLoss::Disconnected,
            after: None,
            was_alive,
        },
        ("subscription_ended", "expired") => Ended::Resubscribe { was_alive },
        // Deleted, access revoked, or a reason this version does not know:
        // none of them is repaired by asking again.
        ("subscription_ended", _) => Ended::Final(StreamLoss::SubscriptionEnded),
        _ => Ended::Final(StreamLoss::Protocol),
    }
}

/// What the listener does after telling the driver how an attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Give up.
    Stop,
    /// Create the subscription again, at once.
    Resubscribe,
    /// Wait, then attach again.
    Pause(Duration),
}

/// How hard the listener is trying to get its stream back.
struct Recovery {
    /// Whether a subscription was recreated and has delivered nothing since.
    has_resubscribed: bool,
    /// The nominal pause before the next attempt.
    backoff: Duration,
}

impl Default for Recovery {
    fn default() -> Self {
        Self {
            has_resubscribed: false,
            backoff: MIN_BACKOFF,
        }
    }
}

impl Recovery {
    /// What to tell the driver about `ended`, and what to do next.
    fn after<C: Clock>(&mut self, ended: Ended, clock: &C) -> (StreamSignal, Next) {
        match ended {
            Ended::Final(loss) => (StreamSignal::Unavailable(loss), Next::Stop),
            Ended::Resubscribe { was_alive } if was_alive || !self.has_resubscribed => {
                self.has_resubscribed = !was_alive;
                // Events are missed until the new subscription is attached;
                // saying so makes the attachment news, and news is followed
                // by a read.
                let gap = StreamSignal::Detached(StreamLoss::SubscriptionEnded);
                (gap, Next::Resubscribe)
            }
            // A subscription that was just made and is gone again will not
            // stay if it is made a third time.
            Ended::Resubscribe { .. } => {
                (StreamSignal::Unavailable(StreamLoss::NotFound), Next::Stop)
            }
            Ended::Retry {
                loss,
                after,
                was_alive,
            } => {
                if was_alive {
                    *self = Self::default();
                }
                let pause = clock.jitter(self.backoff / 2, self.backoff);
                self.backoff = (self.backoff * 2).min(MAX_BACKOFF);
                let pause = pause.max(after.unwrap_or_default());
                (StreamSignal::Detached(loss), Next::Pause(pause))
            }
        }
    }
}

/// How an attempt ends when the token to make it with cannot be had.
fn without_token(failure: FetchFailure) -> Ended {
    match failure {
        FetchFailure::InvalidRequest => Ended::Final(StreamLoss::InvalidRequest),
        FetchFailure::Deferred(_) => Refusal::retry(StreamLoss::Deferred).into(),
        FetchFailure::Transient => Refusal::retry(StreamLoss::Disconnected).into(),
        // Reading a token never fails for want of a policy; the last three are
        // named only so that a new failure cannot be forgotten here.
        FetchFailure::AccessDenied
        | FetchFailure::Signing
        | FetchFailure::Protocol
        | FetchFailure::Requirements(_)
        | FetchFailure::NoRequiredChecks => Ended::Final(StreamLoss::Forbidden),
    }
}

/// How an attempt ends when the stream request got an ordinary reply.
fn not_a_stream(response: &Response<Bytes>) -> Ended {
    match refusal(response) {
        // The subscription expired while nothing was attached.
        Refusal::Final(StreamLoss::NotFound) => Ended::Resubscribe { was_alive: false },
        // A success that is not a stream is not this protocol.
        _ if response.status().is_success() => Ended::Final(StreamLoss::Protocol),
        other => other.into(),
    }
}

/// An open stream, with the renewal deadline of the token that opened it.
///
/// The deadline is fixed when the stream opens. The token holder is shared
/// with the snapshot reader, which may renew first; the holder would then
/// describe the replacement, while this connection still rides on the token
/// it was opened with.
struct Attached<B> {
    /// The stream's body.
    body: B,
    /// Reading of the monotonic clock at which that token is due for renewal.
    renew_at: Duration,
}

/// Listens to the event stream of one pull request.
pub(crate) struct Listener<'a, H, C, P> {
    /// Client for the subscription and stream requests.
    pub(crate) api: ApiClient<'a, H>,
    /// The token the observation reads with.
    pub(crate) tokens: &'a Tokens<'a, C, P>,
    /// Time source.
    pub(crate) clock: &'a C,
    /// What this host knows about the preview.
    pub(crate) capability: &'a dyn StreamCapability,
    /// Installation whose account the preview is enabled for, or not.
    pub(crate) installation_id: u64,
    /// Web address of the pull request.
    pub(crate) resource_url: String,
}

impl<H, C, P> Listener<'_, H, C, P>
where
    H: HttpPort + StreamPort,
    C: Clock,
    P: TokenProvider,
{
    /// Whether the account is known to lack the preview. A ledger that cannot
    /// be read knows nothing: the watch asks GitHub, through the same ledger
    /// that defers every other request.
    async fn is_known_disabled(&self) -> bool {
        match self
            .capability
            .is_known_disabled(self.installation_id)
            .await
        {
            Ok(is_disabled) => is_disabled,
            Err(error) => {
                tracing::warn!(%error, "event stream enrolment unknown; asking GitHub");
                false
            }
        }
    }

    /// Remember that the account lacks the preview. Forgetting costs one
    /// request next time, nothing more.
    async fn note_disabled(&self) {
        if let Err(error) = self.capability.note_disabled(self.installation_id).await {
            tracing::warn!(%error, "could not record that event streams are not enabled");
        }
    }

    /// Listen until no stream can be had or nobody is being told.
    ///
    /// The future is meant to be dropped when the observation ends; nothing
    /// needs cleaning up, because a subscription is never deleted here: it
    /// is shared by every watch of the same pull request and expires by
    /// itself.
    pub(crate) async fn run(&self, signals: Signals) {
        if self.is_known_disabled().await {
            // If the observation has already ended, nobody needs to know.
            signals
                .send(StreamSignal::Unavailable(StreamLoss::NotEnabled))
                .await
                .ok();
            return;
        }
        let mut subscription = None;
        let mut recovery = Recovery::default();
        loop {
            let ended = self.listen_once(&mut subscription, &signals).await;
            let (next, is_heard) = self.report_end(ended, &mut recovery, &signals).await;
            match next {
                Next::Resubscribe if is_heard => subscription = None,
                Next::Pause(pause) if is_heard => self.clock.sleep(pause).await,
                _ => return,
            }
        }
    }

    /// Record a preview refusal before reporting the stream's outcome.
    async fn report_end(
        &self,
        ended: Ended,
        recovery: &mut Recovery,
        signals: &Signals,
    ) -> (Next, bool) {
        let (signal, next) = recovery.after(ended, self.clock);
        if signal == StreamSignal::Unavailable(StreamLoss::NotEnabled) {
            self.note_disabled().await;
        }
        (next, signals.send(signal).await.is_ok())
    }

    /// Subscribe if need be, attach, and read until the stream ends.
    async fn listen_once(
        &self,
        subscription: &mut Option<SubscriptionId>,
        signals: &Signals,
    ) -> Ended {
        let attached = match self.attach(subscription).await {
            Ok(attached) => attached,
            Err(ended) => return ended,
        };
        if signals.send(StreamSignal::Attached).await.is_err() {
            return Ended::Final(StreamLoss::Disconnected);
        }
        self.read(attached, signals).await
    }

    /// Open the stream of `subscription`, creating the subscription first
    /// when there is none.
    async fn attach(
        &self,
        subscription: &mut Option<SubscriptionId>,
    ) -> Result<Attached<H::Body>, Ended> {
        let token = self.tokens.fresh().await.map_err(without_token)?;
        // Read with nothing awaited since the token was taken, so that the
        // deadline is this token's and nobody else's.
        let renew_at = self.clock.elapsed() + self.tokens.renewal_due_in();
        let id = match subscription.take() {
            Some(id) => id,
            None => subscribe(&self.api, &token, &self.resource_url).await?,
        };
        let opened = self.api.open_stream(&id.events_path(), &token).await;
        *subscription = Some(id);
        match opened.map_err(Refusal::from)? {
            Opened::Stream(_, body) => Ok(Attached { body, renew_at }),
            Opened::Collected(response) => Err(not_a_stream(&response)),
        }
    }

    /// The next piece of the stream, or why the stream must be left.
    ///
    /// The stream was opened with a token that will expire. When its renewal
    /// falls due the stream is left so that it can be attached again with
    /// the replacement; the gap is announced like any other, so the pull
    /// request is read again.
    async fn next_chunk<B: Chunks>(&self, attached: &mut Attached<B>) -> Result<Bytes, StreamLoss> {
        let until_renewal = attached.renew_at.saturating_sub(self.clock.elapsed());
        if until_renewal.is_zero() {
            // Asked first, because a stream that always has data ready
            // would otherwise never let the timer below be polled.
            return Err(StreamLoss::TokenRenewal);
        }
        let chunk = tokio::select! {
            biased;
            chunk = attached.body.chunk() => chunk,
            () = self.clock.sleep(IDLE_TIMEOUT.min(until_renewal)) => {
                return Err(if until_renewal > IDLE_TIMEOUT {
                    StreamLoss::Disconnected
                } else {
                    StreamLoss::TokenRenewal
                });
            }
        };
        match chunk {
            Ok(Some(bytes)) => Ok(bytes),
            _ => Err(StreamLoss::Disconnected),
        }
    }

    /// Read an attached stream until it ends, fails, or goes quiet.
    async fn read<B: Chunks>(&self, mut attached: Attached<B>, signals: &Signals) -> Ended {
        let mut parser = Parser::default();
        let mut was_alive = false;
        loop {
            let bytes = match self.next_chunk(&mut attached).await {
                Ok(bytes) => bytes,
                Err(loss) => {
                    return Ended::Retry {
                        loss,
                        after: None,
                        was_alive,
                    };
                }
            };
            let Ok(items) = parser.feed(&bytes) else {
                // A server that sends frames this large is not speaking
                // the protocol; polling is the safe answer.
                return Ended::Final(StreamLoss::Protocol);
            };
            for item in items {
                let Item::Event(frame) = item else {
                    was_alive = true;
                    continue;
                };
                if frame.event == END_EVENT {
                    return after_end(&frame.data, was_alive);
                }
                was_alive = true;
                if signals.send(StreamSignal::Hint).await.is_err() {
                    return Ended::Final(StreamLoss::Disconnected);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "listener_tests.rs"]
mod tests;
