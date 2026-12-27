//! GraphQL client utilities and pagination helpers.
//!
//! The API module exposes a [`GraphQLClient`] for issuing typed
//! `graphql_client` operations, with cursor pagination driven through the
//! [`CursorVariables`] trait.

pub(crate) mod client;
pub(crate) mod deserialize;
mod error;
mod pagination;
mod retry;
pub(crate) mod scalars;

pub(crate) use client::TransportFailure;
pub(crate) use client::build_graphql_client;
pub use client::{Endpoint, GraphQLClient, PreparedTranscript, Token};
pub use error::{EnvelopeKind, GraphQlError, GraphQlProblem, HttpGraphQlDetails, PaginationError};
#[cfg(test)]
pub(crate) use pagination::MAX_PAGES;
pub use pagination::PageInfo;
pub(crate) use pagination::{
    CursorHistory, CursorVariables, page_limit_error, page_limit_exceeded, traverse_pages,
};
pub use retry::RetryConfig;
