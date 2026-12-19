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
    /// Safe, process-bound warning emitter supplied by the composition root.
    warn: fn(),
}

impl<'a> Stages<'a> {
    /// Bind an invocation budget and termination listener to its stages.
    pub(crate) fn new(deadline: Instant, cancel: &'a Cancel, warn: fn()) -> Self {
        Self {
            deadline,
            cancel,
            warn,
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
        let started = Instant::now();
        let result = bounded(self.deadline, operation, self.cancel.clone())
            .instrument(tracing::info_span!("reply_stage", stage = name))
            .await;
        metrics::histogram!("vk_reply_stage_duration_seconds", "stage" => name)
            .record(started.elapsed().as_secs_f64());
        result
    }

    fn reconciliation(&self, outcome: &'static str) {
        tracing::info!(stage = "reconciliation", outcome, "reply reconciliation");
    }

    fn same_author(&self) {
        (self.warn)();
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
                Err(Failure::new("timeout", "deadline_exceeded")),
            () = cancellation =>
                Err(Failure::new("interrupted", "interrupted")),
            result = operation => Ok(result),
    }
}
