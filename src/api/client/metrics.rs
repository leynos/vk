//! Bounded metrics for the GraphQL HTTP transport.
//!
//! The transport owns these observations because it alone distinguishes HTTP,
//! timeout, transport, body-read, and body-limit outcomes. Labels are fixed
//! classifications rather than request data, keeping tokens, payloads, URLs,
//! operation names, and response content out of metric cardinality.

use metrics::{Unit, counter, histogram};
use std::time::Instant;
use tracing::Span;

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
pub(super) fn record_page_limit() {
    counter!(
        description: "Count GraphQL paginations stopped by the configured page limit.",
        PAGE_LIMIT_COUNT
    )
    .increment(1);
}

/// Outcome of one GraphQL transport attempt expressed with bounded labels.
#[derive(Clone, Copy, Debug)]
pub(super) enum GraphQLAttemptOutcome {
    /// The HTTP exchange completed with a response status.
    Response {
        /// HTTP status returned by the server.
        status: u16,
    },
    /// The whole-exchange deadline expired.
    Timeout {
        /// Status received before the deadline elapsed, if response headers arrived.
        status: Option<u16>,
    },
    /// Request construction or the transport failed before a response arrived.
    TransportFailure,
    /// Reading a response body failed after headers arrived.
    BodyReadFailure {
        /// HTTP status returned before the body read failed.
        status: u16,
    },
    /// The response body exceeded the configured byte limit.
    BodyLimitFailure {
        /// HTTP status returned before the limit was exceeded.
        status: u16,
    },
}

impl GraphQLAttemptOutcome {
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

/// Classify every possible status value into a fixed label set.
pub(crate) fn status_class(status: u16) -> &'static str {
    match status {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        500..=599 => "5xx",
        _ => "other",
    }
}

/// Record the current attempt with its duration and bounded labels.
pub(super) fn record_transport_attempt(started_at: Instant, outcome: GraphQLAttemptOutcome) {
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

/// Record one GraphQL attempt stopped by an authoritative rate limit.
pub(super) fn record_rate_limit(
    limit: crate::github_rate_limit::RateLimit,
    operation: &str,
    status: u16,
    observed: std::time::SystemTime,
) {
    metrics::describe_counter!(
        "vk.api.graphql.rate_limit.total",
        "GraphQL attempts stopped by GitHub rate limits"
    );
    counter!("vk.api.graphql.rate_limit.total", "adapter" => "graphql", "kind" => limit.kind.as_str(), "outcome" => "stopped").increment(1);
    tracing::warn!(
        operation,
        status,
        kind = limit.kind.as_str(),
        retry_after_seconds = limit.retry_after_seconds(observed),
        "GitHub rate limit stopped the GraphQL attempt"
    );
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
    #[case(GraphQLAttemptOutcome::Response { status: 200 })]
    #[case(GraphQLAttemptOutcome::Response { status: 503 })]
    #[case(GraphQLAttemptOutcome::Timeout { status: None })]
    #[case(GraphQLAttemptOutcome::Timeout { status: Some(503) })]
    #[case(GraphQLAttemptOutcome::TransportFailure)]
    #[case(GraphQLAttemptOutcome::BodyReadFailure { status: 503 })]
    #[case(GraphQLAttemptOutcome::BodyLimitFailure { status: 503 })]
    fn records_bounded_metrics_for_each_transport_outcome(#[case] attempt: GraphQLAttemptOutcome) {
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

    #[test]
    fn rate_limit_counter_records_one_stopped_attempt() {
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        let limit = crate::github_rate_limit::RateLimit {
            kind: crate::github_rate_limit::LimitKind::Secondary,
            wait: None,
        };
        with_local_recorder(&recorder, || {
            record_rate_limit(limit, "Test", 429, std::time::UNIX_EPOCH);
        });
        let expected = Key::from_parts(
            "vk.api.graphql.rate_limit.total",
            vec![
                Label::new("adapter", "graphql"),
                Label::new("kind", "secondary"),
                Label::new("outcome", "stopped"),
            ],
        );
        assert!(
            snapshotter
                .snapshot()
                .into_vec()
                .iter()
                .any(|(key, _, _, value)| {
                    *key == metrics_util::CompositeKey::new(MetricKind::Counter, expected.clone())
                        && matches!(value, DebugValue::Counter(1))
                }),
            "one classified attempt must emit one bounded stop counter"
        );
    }

    proptest! {
        #[test]
        fn status_and_outcome_labels_stay_within_the_documented_sets(status in any::<u16>()) {
            let outcomes = [
                GraphQLAttemptOutcome::Response { status },
                GraphQLAttemptOutcome::Timeout { status: None },
                GraphQLAttemptOutcome::Timeout {
                    status: Some(status),
                },
                GraphQLAttemptOutcome::TransportFailure,
                GraphQLAttemptOutcome::BodyReadFailure { status },
                GraphQLAttemptOutcome::BodyLimitFailure { status },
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
