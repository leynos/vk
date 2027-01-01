//! Deadline, cancellation, tracing and metric adapters for the reply service.

use super::Failure;
use super::service;
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::future::Future;
pub(crate) use tokio::time::Instant;
use tracing::Instrument;

/// One cancellation signal shared across every stage of an invocation.
pub(crate) type Cancel = Shared<BoxFuture<'static, ()>>;

/// Keep a single listener alive so a signal between stages remains observable.
pub(crate) fn cancellation(listener: impl Future<Output = ()> + Send + 'static) -> Cancel {
    listener.boxed().shared()
}

/// Invocation-owned stage adapter; the domain sees only its effect-running port.
pub(crate) struct Stages<'a> {
    /// One absolute budget shared by every stage.
    deadline: Instant,
    /// One latched termination listener for the invocation.
    cancel: &'a Cancel,
    /// Invocation time for elapsed measurements.
    now: fn() -> Instant,
}

impl<'a> Stages<'a> {
    /// Give cancellation tests a shared one-second backstop.
    #[cfg(test)]
    pub(crate) fn for_test(cancel: &'a Cancel) -> Self {
        let deadline = Instant::now() + std::time::Duration::from_secs(1);
        Self::new(deadline, cancel, Instant::now)
    }

    /// Bind an invocation budget and termination listener to its stages.
    pub(crate) fn new(deadline: Instant, cancel: &'a Cancel, now: fn() -> Instant) -> Self {
        Self {
            deadline,
            cancel,
            now,
        }
    }
}

impl service::Stages for Stages<'_> {
    /// Observe one named stage while the generic selector only enforces bounds.
    async fn bounded<T>(
        &self,
        name: &'static str,
        operation: impl Future<Output = T>,
    ) -> Result<T, Failure> {
        let started = (self.now)();
        let result = bounded(self.deadline, operation, self.cancel.clone())
            .instrument(tracing::info_span!("reply_stage", stage = name))
            .await;
        metrics::histogram!("vk_reply_stage_duration_seconds", "stage" => name).record(
            (self.now)()
                .saturating_duration_since(started)
                .as_secs_f64(),
        );
        result
    }
}

/// Bound one stage and keep its cancellation separate from its own result.
pub(crate) async fn bounded<T>(
    deadline: Instant,
    operation: impl Future<Output = T>,
    cancellation: impl Future<Output = ()>,
) -> Result<T, Failure> {
    tokio::select! {
            biased;
            () = tokio::time::sleep_until(deadline) =>
                Err(Failure::new(crate::reply::outcome::FailureClass::Timeout, "deadline_exceeded")),
            () = cancellation =>
                Err(Failure::new(crate::reply::outcome::FailureClass::Interrupted, "interrupted")),
            result = operation => Ok(result),
    }
}
