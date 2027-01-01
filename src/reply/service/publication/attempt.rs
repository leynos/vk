//! Track the one write and classify cancellation at its dispatch boundary.

use super::{Failure, Stages};
use crate::reply::outcome::{FailureClass, WriteState};
use std::{
    cell::{Cell, RefCell},
    future::Future,
};

/// Observable write phases independent of parsing the POST response body.
pub(crate) struct PostAttempt<'a> {
    /// The one composed message authorized for this request.
    pub(crate) body: &'a str,
    /// Stays available to the caller when cancellation drops the future.
    phase: Cell<PostPhase>,
    /// Validated link taken from an accepted response once its body decodes as
    /// JSON, before the stored comment is validated.
    pub(super) accepted_url: Cell<Option<String>>,
    /// Definite HTTP refusal received before response-body decoding.
    refusal: RefCell<Option<Failure>>,
}

/// Last observed stage of the one attempted write.
#[derive(Clone, Copy)]
pub(super) enum PostPhase {
    /// The write future has not been polled.
    Idle,
    /// The transport may have sent request bytes.
    Dispatched,
    /// GitHub returned HTTP 201.
    Accepted,
    /// GitHub returned a definitive 4xx rejection.
    Rejected,
}

impl<'a> PostAttempt<'a> {
    /// Start before the POST future is first polled.
    pub(in crate::reply) fn new(body: &'a str) -> Self {
        Self {
            body,
            phase: Cell::new(PostPhase::Idle),
            accepted_url: Cell::new(None),
            refusal: RefCell::new(None),
        }
    }
    /// The HTTP request future has started and may have sent bytes.
    fn dispatched(&self) {
        self.phase.set(PostPhase::Dispatched);
    }
    /// GitHub returned HTTP 201, so a comment is known to exist.
    pub(crate) fn accepted(&self) {
        self.phase.set(PostPhase::Accepted);
    }
    /// Retain only a validated link for an accepted write.
    pub(crate) fn record_url(&self, url: Option<String>) {
        if matches!(self.phase(), PostPhase::Accepted) {
            self.accepted_url.set(url);
        }
    }
    /// Preserve a definite refusal even when decoding or cancellation fails.
    pub(crate) fn rejected(&self, failure: Failure) {
        self.refusal.replace(Some(failure));
        self.phase.set(PostPhase::Rejected);
    }
    /// Return the definitive refusal once for request-local timeout handling.
    pub(crate) fn take_refusal(&self) -> Option<Failure> {
        self.refusal.borrow_mut().take()
    }
    /// Snapshot the phase when a timeout or interruption cancels the future.
    pub(super) fn phase(&self) -> PostPhase {
        self.phase.get()
    }
}

/// Preserve the last known write phase when a stage loses its future.
fn classify_cancel(attempt: &PostAttempt<'_>, error: Failure) -> Failure {
    match attempt.phase() {
        PostPhase::Idle => error,
        PostPhase::Accepted => Failure::unverified("post_response_invalid", WriteState::Posted),
        PostPhase::Dispatched => super::recovery::unknown(),
        PostPhase::Rejected => attempt
            .take_refusal()
            .unwrap_or_else(|| Failure::new(FailureClass::Failed, "rejected")),
    }
}

/// Bound the write while preserving whether its future was polled and whether 201 arrived.
pub(super) async fn post_stage<T>(
    stages: &impl Stages,
    attempt: &PostAttempt<'_>,
    write: impl Future<Output = Result<T, Failure>>,
) -> Result<Result<T, Failure>, Failure> {
    stages
        .bounded("post", async {
            attempt.dispatched();
            write.await
        })
        .await
        .map_err(|error| classify_cancel(attempt, error))
}
