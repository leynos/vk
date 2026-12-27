//! Typed GitHub GraphQL execution with explicit transport, retry and pagination policy.
//!
//! Applications own their schema, query documents and credentials. See
//! `examples/consumer.rs` for a standalone local execution.

pub mod bounded_http;
mod decoder;
mod error;
pub mod github_rate_limit;
mod helpers;
pub mod http_status;
mod metrics;
mod operation;
mod operation_kind;
mod pagination;
mod port;
mod request_loop;
mod response;
mod retry;
mod transport;
mod transport_request;
mod types;

pub use error::{EnvelopeKind, GraphQlError, GraphQlProblem, HttpGraphQlDetails, PaginationError};
pub use helpers::{BODY_SNIPPET_LEN, snippet};
pub use metrics::{MetricsRecorder, TranscriptFailure, record_transcript_failure};
pub use operation::execute;
pub use operation_kind::is_read_query;
pub use pagination::{CursorHistory, CursorVariables, MAX_PAGES, PageInfo, traverse_pages};
pub use port::{
    AttemptOutcome, AttemptRecorder, GraphQlHttpResponse, GraphQlRequest, GraphQlTransport,
    GraphQlTransportError, ResponseMetadata, ResponseSizeError,
};
pub use request_loop::{
    NoopObserver, ResponseObserver, RetryPolicy, SingleAttemptError, run_payload_once,
    run_payload_with_transport,
};
pub use response::HttpResponse;
pub use retry::RetryConfig;
pub use transport::{Transport, TransportFailure};
pub use types::{Endpoint, Token};
