//! Application adapters that supply credentials and transcript policy to the executor.

pub(crate) mod client;
pub(crate) mod deserialize;
pub(crate) mod scalars;

#[cfg(test)]
pub use client::PreparedTranscript;
pub(crate) use client::{GraphQLClient, build_graphql_client};
pub(crate) use vk_graphql::{
    CursorVariables, Endpoint, GraphQlError, GraphQlProblem, PageInfo, PaginationError,
    TransportFailure, traverse_pages,
};
#[cfg(test)]
pub(crate) use vk_graphql::{MAX_PAGES, RetryConfig};
