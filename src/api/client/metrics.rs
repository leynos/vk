//! Bounded metrics for the GraphQL HTTP transport.
//!
//! The direct client injects this recorder into its HTTP adapter. The adapter
//! reports bounded attempt outcomes; this module selects stable metric labels
//! without putting tokens, payloads, URLs, or response content in cardinality.

use metrics::{Unit, counter, histogram};
use tokio::time::Instant;
use tracing::Span;

use super::port::{AttemptOutcome, AttemptRecorder};

/// Metric counting GraphQL transport attempts.
const REQUEST_COUNT: &str = "vk.api.graphql_transport.requests.total";
/// Metric recording GraphQL transport attempt duration in seconds.
const REQUEST_DURATION: &str = "vk.api.graphql_transport.duration.seconds";
/// Metric counting retry decisions after failed GraphQL requests.
const RETRY_COUNT: &str = "vk.api.graphql.retries.total";
/// Metric counting pagination traversals stopped by the hard page limit.
const PAGE_LIMIT_COUNT: &str = "vk.api.graphql.pagination.page_limit.total";
/// Metric counting best-effort transcript recording failures by fixed stage.
const TRANSCRIPT_FAILURE_COUNT: &str = "vk.api.graphql.transcript.failures.total";

/// Fixed failure stages for best-effort GraphQL transcript recording.
#[derive(Clone, Copy, Debug)]
pub(super) enum TranscriptFailure {
    /// Serializing the transcript JSON entry failed.
    Serialization,
    /// Acquiring the transcript writer lock failed.
    Lock,
    /// Writing the transcript entry failed.
    Write,
    /// Flushing the transcript writer failed.
    Flush,
}

impl TranscriptFailure {
    /// Return the bounded metric label for this failure stage.
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Serialization => "serialization",
            Self::Lock => "lock",
            Self::Write => "write",
            Self::Flush => "flush",
        }
    }
}

/// Record a best-effort GraphQL transcript failure.
pub(super) fn record_transcript_failure(failure: TranscriptFailure) {
    counter!(
        description: "Count GraphQL transcript recording failures by fixed stage.",
        TRANSCRIPT_FAILURE_COUNT,
        "stage" => failure.label(),
    )
    .increment(1);
}

/// Record one retry decision without attaching request-specific labels.
pub(super) fn record_retry() {
    counter!(
        description: "Count retry decisions for GraphQL requests.",
        RETRY_COUNT
    )
    .increment(1);
}

/// Record a traversal stopped by the GraphQL pagination page limit.
pub(in crate::api) fn record_page_limit() {
    counter!(
        description: "Count GraphQL paginations stopped by the configured page limit.",
        PAGE_LIMIT_COUNT
    )
    .increment(1);
}

impl AttemptOutcome {
    /// Return the fixed metric labels for this outcome.
    fn labels(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Response { status } if (200..300).contains(&status) => {
                ("success", status_class(status), "none")
            }
            Self::Response { status } => ("failure", status_class(status), "http_status"),
            Self::Timeout { status } => ("failure", status.map_or("none", status_class), "timeout"),
            Self::TransportFailure => ("failure", "none", "transport"),
            Self::BodyReadFailure { status } => ("failure", status_class(status), "body_read"),
            Self::BodyLimitFailure { status } => ("failure", status_class(status), "body_limit"),
        }
    }
}

use crate::http_status::status_class;

/// Record the current attempt with its duration and bounded labels.
fn record_transport_attempt(started_at: Instant, outcome: AttemptOutcome) {
    let (outcome, status_class, failure_category) = outcome.labels();
    Span::current().record("outcome", outcome);
    Span::current().record("status_class", status_class);
    Span::current().record("failure_category", failure_category);
    counter!(
        description: "Count GraphQL HTTP transport attempts by bounded outcome.",
        REQUEST_COUNT,
        "outcome" => outcome,
        "status_class" => status_class,
        "failure_category" => failure_category,
    )
    .increment(1);
    histogram!(
        description: "Measure elapsed seconds for GraphQL HTTP transport attempts.",
        unit: Unit::Seconds,
        REQUEST_DURATION,
        "outcome" => outcome,
        "status_class" => status_class,
        "failure_category" => failure_category,
    )
    .record(started_at.elapsed().as_secs_f64());
}

/// Production metrics recorder selected at client assembly.
pub(super) struct MetricsRecorder;

impl AttemptRecorder for MetricsRecorder {
    fn record(&self, started_at: Instant, outcome: AttemptOutcome) {
        record_transport_attempt(started_at, outcome);
    }
}

#[cfg(test)]
mod tests {
    //! Tests for GraphQL transport metrics.

    use super::*;
    use metrics::{Key, Label, with_local_recorder};
    use metrics_util::{
        MetricKind,
        debugging::{DebugValue, DebuggingRecorder},
    };
    use proptest::prelude::*;
    use rstest::rstest;

    #[rstest]
    #[case(AttemptOutcome::Response { status: 200 })]
    #[case(AttemptOutcome::Response { status: 503 })]
    #[case(AttemptOutcome::Timeout { status: None })]
    #[case(AttemptOutcome::Timeout { status: Some(503) })]
    #[case(AttemptOutcome::TransportFailure)]
    #[case(AttemptOutcome::BodyReadFailure { status: 503 })]
    #[case(AttemptOutcome::BodyLimitFailure { status: 503 })]
    fn records_bounded_metrics_for_each_transport_outcome(#[case] attempt: AttemptOutcome) {
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        let (outcome, status_class, failure_category) = attempt.labels();
        with_local_recorder(&recorder, || {
            record_transport_attempt(Instant::now(), attempt);
        });

        let snapshot = snapshotter.snapshot().into_vec();
        let labels = vec![
            Label::new("outcome", outcome),
            Label::new("status_class", status_class),
            Label::new("failure_category", failure_category),
        ];
        assert!(snapshot.iter().any(|(key, _, _, value)| {
            *key == metrics_util::CompositeKey::new(
                MetricKind::Counter,
                Key::from_parts(REQUEST_COUNT, labels.clone()),
            ) && *value == DebugValue::Counter(1)
        }));
        assert!(snapshot.iter().any(|(key, unit, _, value)| {
            *key == metrics_util::CompositeKey::new(
                MetricKind::Histogram,
                Key::from_parts(REQUEST_DURATION, labels.clone()),
            ) && *unit == Some(Unit::Seconds)
                && matches!(value, DebugValue::Histogram(samples) if samples.len() == 1)
        }));
    }

    proptest! {
        #[test]
        fn status_and_outcome_labels_stay_within_the_documented_sets(status in any::<u16>()) {
            let outcomes = [
                AttemptOutcome::Response { status },
                AttemptOutcome::Timeout { status: None },
                AttemptOutcome::Timeout {
                    status: Some(status),
                },
                AttemptOutcome::TransportFailure,
                AttemptOutcome::BodyReadFailure { status },
                AttemptOutcome::BodyLimitFailure { status },
            ];
            for outcome in outcomes {
                let (outcome, status_class, failure_category) = outcome.labels();
                prop_assert!(matches!(outcome, "success" | "failure"));
                prop_assert!(matches!(status_class, "none" | "1xx" | "2xx" | "3xx" | "4xx" | "5xx" | "other"));
                prop_assert!(matches!(failure_category, "none" | "http_status" | "timeout" | "transport" | "body_read" | "body_limit"));
            }
        }
    }
}
