//! Repository discovery adapters for reference orchestration.

use std::io;
use std::path::Path;

use super::RepoInfo;
use crate::VkError;

/// Read the active branch from Git.
pub(crate) async fn current_branch(dir: Option<&Path>) -> Result<Option<String>, VkError> {
    use crate::git_discovery::GitOutput;
    let output = crate::git_discovery::current_branch(dir.unwrap_or_else(|| Path::new(".")))
        .await
        .map_err(|source| VkError::GitDiscovery {
            source: Box::new(source),
        })?;
    match output {
        GitOutput::Value(branch) => Ok(Some(branch)),
        GitOutput::Detached => Ok(None),
        GitOutput::Missing => Err(VkError::RepoNotFound),
    }
}

/// Read the last fetched upstream from Git.
pub(crate) async fn repo_from_fetch_head(dir: Option<&Path>) -> io::Result<Option<RepoInfo>> {
    crate::git_discovery::fetch_repository(dir.unwrap_or_else(|| Path::new("."))).await
}

/// Read the configured origin from Git.
pub(crate) async fn repo_from_origin(dir: Option<&Path>) -> io::Result<Option<RepoInfo>> {
    crate::git_discovery::origin(dir.unwrap_or_else(|| Path::new("."))).await
}

/// Discover the fetched upstream before falling back to the origin remote.
/// A failed read must never silently select the fork instead.
pub(crate) async fn discover_repository(dir: Option<&Path>) -> Result<RepoInfo, VkError> {
    let failure = |source| VkError::GitDiscovery {
        source: Box::new(source),
    };
    if let Some(repo) = repo_from_fetch_head(dir).await.map_err(failure)? {
        tracing::debug!(owner = %repo.owner, name = %repo.name, "resolved repo from FETCH_HEAD");
        return Ok(repo);
    }
    let repo = repo_from_origin(dir)
        .await
        .map_err(failure)?
        .ok_or(VkError::RepoNotFound)?;
    tracing::debug!(owner = %repo.owner, name = %repo.name, "resolved repo from origin remote");
    Ok(repo)
}
