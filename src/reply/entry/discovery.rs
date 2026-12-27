//! Reply-specific error mapping for shared bounded Git discovery.

use std::path::Path;

use super::Failure;

/// Discover a repository for a short reply reference.
pub(super) async fn repository() -> Result<Option<String>, Failure> {
    crate::git_discovery::repository_in(Path::new("."))
        .await
        .map_err(|error| {
            tracing::debug!(kind = ?error.kind(), "reply repository discovery failed");
            Failure::new("failed", "repository_discovery_failed")
        })
}
