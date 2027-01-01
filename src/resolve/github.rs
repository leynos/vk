//! The resolution port served by GitHub: GraphQL for the thread, REST for the
//! reply.

use super::{CommentRef, ResolutionApi, ResolveOptions, graphql};
#[cfg(feature = "unstable-rest-resolve")]
use super::{ReplyOutcome, rest};
use crate::api::build_graphql_client;
use crate::{GraphQLClient, VkError};
#[cfg(feature = "unstable-rest-resolve")]
use std::time::Duration;

/// GitHub clients for one resolution.
pub(crate) struct GitHubResolution {
    /// Client for the thread lookup and the resolve mutation.
    gql: GraphQLClient,
    /// Credential for the REST reply.
    #[cfg(feature = "unstable-rest-resolve")]
    token: String,
    /// Total deadline applied to the REST reply.
    #[cfg(feature = "unstable-rest-resolve")]
    timeout: Duration,
    /// Connection deadline applied to the REST reply.
    #[cfg(feature = "unstable-rest-resolve")]
    connect_timeout: Duration,
}

impl GitHubResolution {
    /// Build the clients from the command's token and options.
    ///
    /// The REST client is built only when a reply is sent, so a resolution
    /// without one never depends on the REST configuration.
    ///
    /// Returns [`VkError`] when the GraphQL client cannot be built.
    pub(crate) fn connect(token: &str, options: &ResolveOptions<'_>) -> Result<Self, VkError> {
        Ok(Self {
            gql: build_graphql_client(token, options.transcript)?,
            #[cfg(feature = "unstable-rest-resolve")]
            token: token.to_owned(),
            #[cfg(feature = "unstable-rest-resolve")]
            timeout: options.timeout,
            #[cfg(feature = "unstable-rest-resolve")]
            connect_timeout: options.connect_timeout,
        })
    }
}

impl ResolutionApi for GitHubResolution {
    async fn thread_id(&self, reference: CommentRef<'_>) -> Result<String, VkError> {
        graphql::get_thread_id(&self.gql, reference).await
    }

    #[cfg(feature = "unstable-rest-resolve")]
    async fn reply(&self, reference: CommentRef<'_>, body: &str) -> Result<ReplyOutcome, VkError> {
        let client = rest::RestClient::new(&self.token, None, self.timeout, self.connect_timeout)?;
        rest::post_reply(&client, reference, body).await
    }

    async fn resolve(&self, thread_id: &str) -> Result<(), VkError> {
        graphql::resolve_thread(&self.gql, thread_id).await
    }
}
