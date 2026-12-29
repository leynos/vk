//! Construct a validated GraphQL client and recover from transcript I/O failures.

use super::{Endpoint, GraphQLClient};
use crate::VkError;
use std::path::Path;
use tracing::warn;

/// Create a [`GraphQLClient`], falling back to no transcript on failure.
///
/// This attempts to initialize the client with the provided `transcript`.
/// If the transcript cannot be created, it emits a `WARN` event (visible when
/// `RUST_LOG` enables warnings) and retries without one.
///
/// # Examples
///
/// ```no_run
/// # use crate::api::build_graphql_client;
/// # fn demo(token: &str, transcript: Option<&std::path::Path>) -> Result<(), crate::VkError> {
/// let client = build_graphql_client(token, transcript, &crate::api::Endpoint::default())?;
/// # let _ = client;
/// # Ok(())
/// # }
/// ```
pub(crate) fn build_graphql_client(
    token: &str,
    transcript: Option<&Path>,
    endpoint: &Endpoint,
) -> Result<GraphQLClient, VkError> {
    match GraphQLClient::with_endpoint(token, endpoint, transcript.map(Path::to_path_buf)) {
        Ok(client) => Ok(client),
        Err(error @ VkError::Io(_)) => {
            warn!("failed to create transcript: {error}");
            GraphQLClient::with_endpoint(token, endpoint, None)
        }
        Err(error) => Err(error),
    }
}
