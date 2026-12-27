//! Typed failures owned by the GraphQL client and its pagination contract.

use serde::Deserialize;
use serde_json::{Map, Value};
use std::time::Duration;
use thiserror::Error;

/// Why a cursor traversal could not make safe progress.
#[derive(Debug, Error)]
pub enum PaginationError {
    /// GitHub said another page exists without supplying its cursor.
    #[error(
        "PageInfo invariant violated: hasNextPage=true but endCursor missing | pageInfo: {page_info}"
    )]
    MissingCursor {
        /// Bounded page metadata retained for the existing diagnostic.
        page_info: Box<str>,
    },
    /// GitHub returned a cursor already seen during this traversal.
    #[error("non-progressing pagination (repeated endCursor)")]
    RepeatedCursor,
    /// The traversal reached its configured page cap.
    #[error("pagination exceeded max pages {max_pages}")]
    PageLimit {
        /// Maximum allowed pages.
        max_pages: usize,
    },
}

/// Response body format observed when a GraphQL envelope cannot be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeKind {
    /// An HTML response, usually from a temporary upstream error page.
    Html,
    /// A malformed response of any other format.
    Other,
}

/// One error returned by GitHub in a GraphQL response envelope.
#[derive(Debug, Deserialize)]
pub struct GraphQlProblem {
    /// True only when the reported path resolves to an explicit null.
    #[serde(skip)]
    pub path_is_null: bool,
    /// GitHub's error category, when supplied.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Human-readable diagnostic from GitHub.
    /// Type-only failures carry no diagnostic text.
    #[serde(default)]
    pub message: String,
    /// GraphQL response path associated with the error.
    pub path: Option<Vec<Value>>,
    /// Additional structured error details supplied by the server.
    pub extensions: Option<Map<String, Value>>,
}

/// Structured GraphQL details retained with a non-success HTTP status.
#[derive(Debug)]
pub struct HttpGraphQlDetails {
    /// Problems reported by GitHub, in response order.
    pub errors: Vec<GraphQlProblem>,
    /// Whether a partial data value was discarded.
    pub has_data: bool,
}

/// A failure at the GraphQL request, response, or cursor boundary.
#[derive(Debug, Error)]
pub enum GraphQlError {
    /// The destination is unsuitable for an authenticated request.
    #[error("invalid API endpoint (expected HTTPS or loopback HTTP)")]
    InvalidEndpoint,
    /// A request or authentication header could not be constructed.
    #[error("request construction failed for {context}: {source}")]
    RequestBuild {
        /// Redacted request context.
        context: Box<str>,
        /// Construction failure.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A request failed before a complete response was available.
    #[error("transport failed for {context}: {source}")]
    Transport {
        /// Redacted request context.
        context: Box<str>,
        /// Transport failure.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The request or body deadline elapsed.
    #[error("request timed out after {duration:?} for {context}")]
    Timeout {
        /// Redacted request context.
        context: Box<str>,
        /// Configured request deadline.
        duration: Duration,
    },
    /// A response body exceeded the bounded collector's size limit.
    #[error("response body exceeds size limit for {context}")]
    BodyLimit {
        /// Redacted request context.
        context: Box<str>,
    },
    /// A response body could not be read.
    #[error("response body failed for {context}: {source}")]
    BodyRead {
        /// Redacted request context.
        context: Box<str>,
        /// Body read failure.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// GitHub explicitly imposed a primary or secondary rate limit.
    #[error(
        "GitHub {kind} rate limit (HTTP {status}){} for {context}",
        retry_after_seconds.map_or_else(
            || "; retry delay unspecified".to_owned(),
            |seconds| format!("; retry after {seconds} seconds"),
        )
    )]
    RateLimit {
        /// All structured problems supplied alongside the limit.
        errors: Vec<GraphQlProblem>,
        /// Whether the envelope included discarded partial data.
        has_data: bool,
        /// Bounded response context.
        context: Box<str>,
        /// Response status.
        status: u16,
        /// GitHub's stable rate-limit category.
        kind: &'static str,
        /// Server-directed delay, when available.
        retry_after_seconds: Option<u64>,
    },
    /// An HTTP 5xx response supplied a bounded retry instruction.
    #[error("HTTP status {status}; retry after {retry_after:?} for {context}")]
    ServerRetryAfter {
        /// Redacted request or response context.
        context: Box<str>,
        /// Response status.
        status: u16,
        /// Delay requested by the server.
        retry_after: Duration,
        /// Structured errors and discarded-data presence from a complete body.
        details: Option<Box<HttpGraphQlDetails>>,
    },
    /// A completed response had a non-success HTTP status.
    #[error("HTTP status {status}: {message}")]
    HttpStatus {
        /// Response status.
        status: u16,
        /// Bounded response diagnostic.
        message: Box<str>,
        /// Structured errors from a completed GraphQL envelope, if present.
        details: Option<Box<HttpGraphQlDetails>>,
    },
    /// The GraphQL envelope itself was malformed.
    #[error("malformed GraphQL envelope (status {status}): {message}")]
    MalformedEnvelope {
        /// Response status.
        status: u16,
        /// Decode diagnostic.
        message: Box<str>,
        /// Bounded response excerpt.
        snippet: Box<str>,
        /// Format classified at the decoder boundary.
        kind: EnvelopeKind,
    },
    /// GitHub returned GraphQL errors; partial data is deliberately discarded.
    #[error("GraphQL errors returned")]
    ApiErrors {
        /// Structured errors, in server order.
        errors: Vec<GraphQlProblem>,
        /// Whether the response also included non-null data.
        has_data: bool,
    },
    /// The envelope contained neither errors nor data.
    #[error("empty GraphQL response (status {status}) for {operation}: {snippet}")]
    MissingData {
        /// Response status.
        status: u16,
        /// Operation that produced the response.
        operation: Box<str>,
        /// Bounded response excerpt.
        snippet: Box<str>,
    },
    /// The data value did not match the expected operation type.
    #[error("undecodable GraphQL data (status {status}): {message}")]
    UndecodableData {
        /// Response status.
        status: u16,
        /// Decode diagnostic including its field path.
        message: Box<str>,
        /// Bounded data excerpt.
        snippet: Box<str>,
    },
    /// A cursor repeated, was absent, or exceeded the page bound.
    #[error(transparent)]
    Pagination(#[from] PaginationError),
    /// Opening the optional transcript failed.
    #[error("transcript I/O error: {0}")]
    TranscriptIo(#[source] Box<std::io::Error>),
}
