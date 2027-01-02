//! Resolve port adapter for GitHub App GraphQL executors.
//!
//! [`AppResolution`] adapts any [`GraphqlExecutor`] to the
//! [`super::ResolutionApi`] port. App credentials never reach the REST reply
//! path: the port refuses any reply before sending a request, because App
//! replies are refused before the port is reached.

#[cfg(feature = "unstable-rest-resolve")]
use super::ReplyOutcome;
use super::{CommentRef, ResolutionApi, graphql};
use crate::VkError;
use crate::api::GraphqlExecutor;

/// Resolves a review thread through a GitHub App GraphQL executor.
pub(crate) struct AppResolution<'a, E: GraphqlExecutor + ?Sized>(&'a E);

impl<'a, E: GraphqlExecutor + ?Sized> AppResolution<'a, E> {
    /// Adapt `executor` to the resolution port.
    #[must_use]
    pub(crate) fn new(executor: &'a E) -> Self {
        Self(executor)
    }
}

impl<E: GraphqlExecutor + ?Sized> ResolutionApi for AppResolution<'_, E> {
    async fn thread_id(&self, reference: CommentRef<'_>) -> Result<String, VkError> {
        graphql::get_thread_id_with(self.0, reference).await
    }

    #[cfg(feature = "unstable-rest-resolve")]
    async fn reply(
        &self,
        _reference: CommentRef<'_>,
        _body: &str,
    ) -> Result<ReplyOutcome, VkError> {
        std::future::ready(Err(VkError::AppReplyUnsupported)).await
    }

    async fn resolve(&self, thread_id: &str) -> Result<(), VkError> {
        graphql::resolve_thread(self.0, thread_id).await
    }
}
