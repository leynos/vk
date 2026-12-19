//! Deadline, cancellation, tracing and metric adapters for the reply service.

use super::Failure;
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

/// Bound one stage and keep its cancellation separate from its own result.
pub(crate) async fn bounded<T>(
    deadline: Instant,
    name: &'static str,
    operation: impl Future<Output = T>,
    cancellation: impl Future<Output = ()>,
) -> Result<T, Failure> {
    let started = Instant::now();
    let result = async {
        tokio::select! {
            biased;
            () = tokio::time::sleep_until(deadline) =>
                Err(Failure::new("timeout", "deadline_exceeded")),
            () = cancellation =>
                Err(Failure::new("interrupted", "interrupted")),
            result = operation => Ok(result),
        }
    }
    .instrument(tracing::info_span!("reply_stage", stage = name))
    .await;
    metrics::histogram!("vk_reply_stage_duration_seconds", "stage" => name)
        .record(started.elapsed().as_secs_f64());
    result
}

/// Bound one fallible operation under the same cancellation policy.
pub(crate) async fn stage<T>(
    deadline: Instant,
    name: &'static str,
    operation: impl Future<Output = Result<T, Failure>>,
    cancel: &Cancel,
) -> Result<T, Failure> {
    bounded(deadline, name, operation, cancel.clone()).await?
}

/// Emit a bounded operational outcome without logging user content or identities.
pub(crate) fn record_attempt(surface: &'static str, outcome: &'static str) {
    metrics::counter!("vk_reply_attempts_total", "surface" => surface, "outcome" => outcome)
        .increment(1);
    tracing::info!(surface, outcome, "reply finished");
}

/// Warn about a self-addressed target without exposing either account name.
pub(crate) fn warn_same_author() {
    tracing::warn!("the target was written by the posting account");
}
