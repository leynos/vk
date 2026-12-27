//! Bounded metrics emitted by the REST review-comment reply boundary.
//!
//! This private module records one observation per non-empty reply attempt.
//! Its labels deliberately exclude repository, pull-request, comment, route,
//! and error values so an application recorder has a fixed cardinality.

use super::rest_invariants::ReplyStatus;
use crate::http_status::status_class;
use http::StatusCode;
use metrics::{Unit, counter, histogram};
use std::time::Instant;

/// Metric counting REST reply attempts.
const REQUEST_COUNT: &str = "vk.resolve.rest_reply.requests.total";
/// Metric recording REST reply duration in seconds.
const REQUEST_DURATION: &str = "vk.resolve.rest_reply.duration.seconds";
/// Metric counting REST reply attempts that exceed the total deadline.
const TIMEOUT_COUNT: &str = "vk.resolve.rest_reply.timeouts.total";

/// Result of one request attempt, expressed with bounded labels.
pub(super) enum ReplyAttemptOutcome {
    /// The REST server returned a response.
    Response {
        /// HTTP status returned by the REST server.
        status: StatusCode,
        /// Classification applied to the HTTP status.
        result: ReplyStatus,
    },
    /// The total request deadline expired.
    Timeout(tokio::time::error::Elapsed),
    /// The REST transport failed before receiving a response.
    TransportFailure(Box<octocrab::Error>),
}

impl ReplyAttemptOutcome {
    /// Return the bounded metric labels for this outcome.
    fn labels(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Response {
                status,
                result: ReplyStatus::Success,
            } => ("success", status_class(status.as_u16()), "none"),
            Self::Response {
                status,
                result: ReplyStatus::NotFound,
            } => ("not_found", status_class(status.as_u16()), "none"),
            Self::Response {
                status,
                result: ReplyStatus::Failure,
            } => ("failure", status_class(status.as_u16()), "http_status"),
            Self::Timeout(_) => ("failure", "none", "timeout"),
            Self::TransportFailure(_) => ("failure", "none", "transport"),
        }
    }
}

/// Records one REST reply attempt and its elapsed duration.
pub(super) fn record_reply_attempt(started_at: Instant, attempt: &ReplyAttemptOutcome) {
    let (outcome, status_class, failure_category) = attempt.labels();
    counter!(
        description: "Count REST review-comment reply attempts by bounded outcome.",
        REQUEST_COUNT,
        "outcome" => outcome,
        "status_class" => status_class,
        "failure_category" => failure_category,
    )
    .increment(1);
    histogram!(
        description: "Measure elapsed seconds for REST review-comment reply attempts.",
        unit: Unit::Seconds,
        REQUEST_DURATION,
        "outcome" => outcome,
        "status_class" => status_class,
        "failure_category" => failure_category,
    )
    .record(started_at.elapsed().as_secs_f64());
    if matches!(attempt, ReplyAttemptOutcome::Timeout(_)) {
        counter!(
            description: "Count REST review-comment replies whose total deadline expired.",
            TIMEOUT_COUNT,
        )
        .increment(1);
    }
}

#[cfg(test)]
mod tests {
    //! Tests for REST reply metrics.

    use super::*;
    use crate::test_utils::scripted_http::{ScriptedReply, ScriptedServer};
    use crate::{
        ref_parser::RepoInfo,
        resolve::{
            CommentRef,
            rest::{RestClient, post_reply},
        },
    };
    use metrics::{Key, Label, with_local_recorder};
    use metrics_util::{
        MetricKind,
        debugging::{DebugValue, DebuggingRecorder},
    };
    use rstest::rstest;
    use std::time::Duration;
    use tokio::{net::TcpListener, runtime::Builder};

    #[derive(Copy, Clone)]
    enum ReplyAttempt {
        Success,
        NotFound,
        Failure,
        Timeout,
        TransportFailure,
    }

    impl ReplyAttempt {
        fn expected_labels(self) -> (&'static str, &'static str, &'static str) {
            match self {
                Self::Success => ("success", "2xx", "none"),
                Self::NotFound => ("not_found", "4xx", "none"),
                Self::Failure => ("failure", "5xx", "http_status"),
                Self::Timeout => ("failure", "none", "timeout"),
                Self::TransportFailure => ("failure", "none", "transport"),
            }
        }

        fn should_succeed(self) -> bool {
            matches!(self, Self::Success | Self::NotFound)
        }

        fn is_timeout(self) -> bool {
            matches!(self, Self::Timeout)
        }

        async fn exercise(self) -> Result<(), crate::VkError> {
            let status = match self {
                Self::Success => 200,
                Self::NotFound => 404,
                Self::Failure => 500,
                Self::Timeout | Self::TransportFailure => return self.socket_failure().await,
            };
            let server = ScriptedServer::start(vec![ScriptedReply::json(status, "{}")])
                .expect("bind REST metrics listener");
            let result = send_reply(&server.url()).await;
            let hits = server.hits();
            server.shutdown().await;
            assert_eq!(hits, 1, "each outcome requires exactly one REST request");
            result
        }

        /// Only a raw socket can model a peer that never sends a response head.
        async fn socket_failure(self) -> Result<(), crate::VkError> {
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind raw REST stub");
            let address = listener.local_addr().expect("read raw REST address");
            let url = format!("http://{address}");
            let peer = async {
                let (stream, _) = listener.accept().await.expect("accept REST request");
                if self.is_timeout() {
                    std::future::pending::<()>().await;
                }
                drop(stream);
                std::future::pending::<()>().await;
            };
            tokio::select! {
                result = send_reply(&url) => result,
                () = peer => unreachable!("peer is held until the request completes"),
            }
        }
    }

    async fn send_reply(url: &str) -> Result<(), crate::VkError> {
        let rest = RestClient::new(
            "token",
            Some(url),
            Duration::from_millis(100),
            Duration::from_secs(1),
        )
        .expect("build REST client");
        let repo = RepoInfo {
            owner: "octocat".into(),
            name: "hello-world".into(),
        };
        let reference = CommentRef {
            repo: &repo,
            pull_number: 1,
            comment_id: 42,
        };
        post_reply(&rest, reference, "reply").await.map(|_| ())
    }

    #[rstest]
    #[case::success(ReplyAttempt::Success)]
    #[case::not_found(ReplyAttempt::NotFound)]
    #[case::failure(ReplyAttempt::Failure)]
    #[case::timeout(ReplyAttempt::Timeout)]
    #[case::transport_failure(ReplyAttempt::TransportFailure)]
    fn records_bounded_metrics_for_each_reply_outcome(#[case] attempt: ReplyAttempt) {
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        with_local_recorder(&recorder, || {
            let runtime = Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build test runtime");
            let result = runtime.block_on(attempt.exercise());
            assert_eq!(
                result.is_ok(),
                attempt.should_succeed(),
                "unexpected REST outcome: {result:?}"
            );
        });

        let snapshot = snapshotter.snapshot().into_vec();
        let (outcome, status_class, failure_category) = attempt.expected_labels();
        let reply_labels = vec![
            Label::new("outcome", outcome),
            Label::new("status_class", status_class),
            Label::new("failure_category", failure_category),
        ];
        assert!(
            snapshot.iter().any(|(key, _, _, value)| {
                *key == metrics_util::CompositeKey::new(
                    MetricKind::Counter,
                    Key::from_parts(REQUEST_COUNT, reply_labels.clone()),
                ) && *value == DebugValue::Counter(1)
            }),
            "expected one labelled request count"
        );
        assert!(
            snapshot.iter().any(|(key, unit, _, value)| {
                *key == metrics_util::CompositeKey::new(
                    MetricKind::Histogram,
                    Key::from_parts(REQUEST_DURATION, reply_labels.clone()),
                ) && *unit == Some(Unit::Seconds)
                    && matches!(value, DebugValue::Histogram(samples) if samples.len() == 1)
            }),
            "expected a single duration sample in seconds"
        );
        let has_timeout_counter = snapshot.iter().any(|(key, _, _, value)| {
            *key == metrics_util::CompositeKey::new(
                MetricKind::Counter,
                Key::from_name(TIMEOUT_COUNT),
            ) && *value == DebugValue::Counter(1)
        });
        assert_eq!(
            has_timeout_counter,
            attempt.is_timeout(),
            "only a timeout increments the timeout counter"
        );
    }
}
