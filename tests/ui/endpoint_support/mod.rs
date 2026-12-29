//! Compile the production endpoint and builder with an inert transport stand-in.
//!
//! Keep the real signatures under test without exposing binary internals.

#[path = "../../../src/api/client/types.rs"]
mod types;
pub use types::Endpoint;
#[path = "../../../src/api/client/builder.rs"]
pub mod builder;

/// Errors used by the real endpoint and builder implementations.
#[derive(Debug, thiserror::Error)]
pub enum VkError {
    #[error("invalid API endpoint")]
    InvalidEndpoint,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Replace transport construction so compile checks perform no runtime work.
pub struct GraphQLClient;

impl GraphQLClient {
    /// Accept the same validated inputs as the production transport constructor.
    pub fn with_endpoint(
        _token: &str,
        _endpoint: &Endpoint,
        _transcript: Option<std::path::PathBuf>,
    ) -> Result<Self, VkError> {
        Ok(Self)
    }
}
