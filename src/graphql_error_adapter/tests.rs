//! Verify every GraphQL-to-command error conversion at the adapter boundary.

use super::*;
use crate::api::PaginationError;
use rstest::rstest;
use std::io;
use vk_graphql::EnvelopeKind;

#[derive(Clone, Copy, Debug)]
enum Case {
    RequestBuild,
    Transport,
    Timeout,
    BodyLimit,
    BodyRead,
    RateLimit,
    ServerRetryAfter,
    HttpStatus,
    MalformedEnvelope,
    ApiErrors,
    MissingData,
    UndecodableData,
    Pagination,
    TranscriptIo,
}

fn problem() -> GraphQlProblem {
    GraphQlProblem {
        path_is_null: false,
        kind: Some("FORBIDDEN".into()),
        message: "visible problem".into(),
        path: None,
        extensions: None,
    }
}

fn source() -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(io::Error::other("controlled source"))
}

impl Case {
    fn error(self) -> GraphQlError {
        match self {
            Self::RequestBuild => GraphQlError::RequestBuild {
                context: "build marker".into(),
                source: source(),
            },
            Self::Transport => GraphQlError::Transport {
                context: "send marker".into(),
                source: source(),
            },
            Self::Timeout => GraphQlError::Timeout {
                context: "timeout marker".into(),
                duration: Duration::from_secs(3),
            },
            Self::BodyLimit => GraphQlError::BodyLimit {
                context: "limit marker".into(),
            },
            Self::BodyRead => GraphQlError::BodyRead {
                context: "read marker".into(),
                source: source(),
            },
            Self::RateLimit => GraphQlError::RateLimit {
                errors: vec![problem()],
                has_data: true,
                context: "secret rate body".into(),
                status: 429,
                kind: "secondary",
                retry_after_seconds: Some(2),
            },
            Self::ServerRetryAfter => GraphQlError::ServerRetryAfter {
                context: "server marker".into(),
                status: 503,
                retry_after: Duration::from_secs(4),
                details: None,
            },
            Self::HttpStatus => GraphQlError::HttpStatus {
                status: 422,
                message: "status marker".into(),
                details: None,
            },
            Self::MalformedEnvelope => GraphQlError::MalformedEnvelope {
                status: 200,
                message: "malformed marker".into(),
                snippet: "snippet marker".into(),
                kind: EnvelopeKind::Other,
            },
            Self::ApiErrors => GraphQlError::ApiErrors {
                errors: vec![problem()],
                has_data: true,
            },
            Self::MissingData => GraphQlError::MissingData {
                status: 200,
                operation: "EmptyOp".into(),
                snippet: "{}".into(),
            },
            Self::UndecodableData => GraphQlError::UndecodableData {
                status: 200,
                message: "decode marker".into(),
                snippet: "value marker".into(),
            },
            Self::Pagination => GraphQlError::Pagination(PaginationError::RepeatedCursor),
            Self::TranscriptIo => {
                GraphQlError::TranscriptIo(Box::new(io::Error::other("transcript marker")))
            }
        }
    }
}

// Each of the 14 conversions was independently replaced by InvalidNumber
// in a separate run of the adapter cases and both missing-resource examples.
// Each corresponding row failed. Replacing ApiErrors also broke the mixed
// problem fallback check. All 16 tests passed without substitution.
#[rstest]
#[case::request_build(Case::RequestBuild, "RequestContext", "build marker")]
#[case::transport(Case::Transport, "RequestContext", "send marker")]
#[case::timeout(Case::Timeout, "RequestContext", "timeout marker")]
#[case::body_limit(Case::BodyLimit, "RequestContext", "limit marker")]
#[case::body_read(Case::BodyRead, "RequestContext", "read marker")]
#[case::rate_limit(Case::RateLimit, "RequestContext", "partial data discarded")]
#[case::server_wait(Case::ServerRetryAfter, "RequestContext", "server marker")]
#[case::http_status(Case::HttpStatus, "HttpStatus", "status marker")]
#[case::malformed(Case::MalformedEnvelope, "BadResponseSerde", "malformed marker")]
#[case::api_errors(
    Case::ApiErrors,
    "ApiErrors",
    "visible problem (partial data discarded)"
)]
#[case::missing_data(Case::MissingData, "EmptyResponse", "EmptyOp: {}")]
#[case::undecodable(Case::UndecodableData, "BadResponseSerde", "decode marker")]
#[case::pagination(Case::Pagination, "Pagination", "repeated endCursor")]
#[case::transcript(Case::TranscriptIo, "Io", "transcript marker")]
fn conversion_preserves_variant_and_diagnostic(
    #[case] case: Case,
    #[case] expected_variant: &str,
    #[case] expected_text: &str,
) {
    let converted = VkError::from(case.error());
    let variant = match &converted {
        VkError::RequestContext { .. } => "RequestContext",
        VkError::HttpStatus(..) => "HttpStatus",
        VkError::BadResponseSerde { .. } => "BadResponseSerde",
        VkError::ApiErrors(..) => "ApiErrors",
        VkError::EmptyResponse { .. } => "EmptyResponse",
        VkError::Pagination(..) => "Pagination",
        VkError::Io(..) => "Io",
        _ => "unexpected",
    };
    assert_eq!(
        variant, expected_variant,
        "wrong command variant for {case:?}: {converted:?}"
    );
    let text = converted.to_string();
    assert!(
        text.contains(expected_text),
        "lost {case:?} diagnostic: {text}"
    );
    if matches!(case, Case::RateLimit) {
        assert!(
            !text.contains("secret rate body"),
            "discarded body leaked: {text}"
        );
    }
    if matches!(case, Case::Transport) {
        let VkError::RequestContext { context, source } = &converted else {
            panic!("transport must retain request context");
        };
        assert_eq!(context.as_ref(), "send marker", "transport context changed");
        assert!(
            source.downcast_ref::<TransportFailure>().is_some(),
            "transport source type changed: {source:?}"
        );
    }
    if matches!(case, Case::MissingData) {
        let VkError::EmptyResponse {
            status,
            operation,
            snippet,
        } = &converted
        else {
            panic!("missing data must retain EmptyResponse");
        };
        assert_eq!(
            (*status, operation.as_ref(), snippet.as_ref()),
            (200, "EmptyOp", "{}"),
            "missing-data fields changed"
        );
    }
}
