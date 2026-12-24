//! GraphQL client utilities and pagination helpers.
//!
//! The API module exposes a [`GraphQLClient`] for issuing typed
//! `graphql_client` operations, with cursor pagination driven through the
//! [`CursorVariables`] trait.

mod client;
pub(crate) mod deserialize;
mod executor;
mod pagination;
mod retry;
pub(crate) mod scalars;

pub(crate) use client::record_page_limit;
pub(crate) use client::status_class;
pub use client::{Endpoint, GraphQLClient, Token};
pub(crate) use client::{
    Transcript, TranscriptEntry, decode_graphql_response, non_success_error, open_transcript,
    write_transcript,
};
pub(crate) use executor::{
    GraphqlExecutor, paginate_operation_as, run_operation, run_operation_as,
};
#[cfg(test)]
pub(crate) use pagination::MAX_PAGES;
pub(crate) use pagination::{
    CursorHistory, CursorVariables, page_limit_error, page_limit_exceeded,
};
pub use retry::RetryConfig;
