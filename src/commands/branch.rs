//! Branch and repository auto-detection for the pull-request subcommand.
//!
//! Resolves the current branch, the target repository and the head
//! repository owner from the command line, `FETCH_HEAD` and the `origin`
//! remote, in that order.

use crate::VkError;
use crate::ref_parser::{
    DefaultRepo, RepoInfo, current_branch, discover_repository, repo_from_origin,
    resolve_repository,
};
use std::path::Path;

/// Context for branch-based PR auto-detection.
pub(super) struct BranchContext {
    /// The target repository (where the PR is opened against).
    pub(super) repo: RepoInfo,
    /// The current branch name.
    pub(super) branch: String,
    /// The head repository owner (from origin remote), used to disambiguate
    /// when multiple forks have PRs with the same branch name.
    pub(super) head_owner: Option<String>,
}

/// Resolve the current branch and repository for PR auto-detection.
///
/// Returns the target repository, the current branch name, and optionally the
/// head repository owner (from the `origin` remote URL) for disambiguating PRs
/// from forks.
///
/// The target repository is resolved from, in order: the `--repo` flag,
/// `FETCH_HEAD`, then the `origin` remote URL. The `origin` fallback handles
/// fresh worktrees where `git fetch` has not been run since creation, so
/// `FETCH_HEAD` does not yet exist. `FETCH_HEAD` is consulted before `origin`
/// because in fork workflows it points at the upstream repository (where PRs
/// live) while `origin` points at the user's fork.
///
/// `repo_from_origin` is called lazily. On the happy path, when `--repo`
/// resolves the repository, git runs twice: once for `symbolic-ref` and once
/// for the head-owner lookup. When `FETCH_HEAD` resolves the repository it runs
/// three times, adding `rev-parse`. The rare `origin` fallback adds one more
/// invocation to keep the fast path allocation-free.
///
/// Git runs in `dir` when it is `Some`, otherwise in the process working
/// directory; tests pass a fixture directory instead of changing the process.
///
/// # Errors
///
/// Returns `VkError::DetachedHead` when the repository is in detached HEAD
/// state, `VkError::InvalidRef` when an explicit `--repo` is invalid, or
/// `VkError::RepoNotFound` when the repository cannot be determined.
pub(super) async fn resolve_branch_and_repo(
    default_repo: DefaultRepo<'_>,
    dir: Option<&Path>,
) -> Result<BranchContext, VkError> {
    let explicit = default_repo.explicit_repository()?;
    let branch = current_branch(dir).await?.ok_or(VkError::DetachedHead)?;
    let repo = resolve_repository(explicit, || discover_repository(dir)).await?;
    let head_owner = repo_from_origin(dir)
        .await
        .map_err(|source| VkError::GitDiscovery {
            source: Box::new(source),
        })?
        .map(|r| r.owner.clone());
    Ok(BranchContext {
        repo,
        branch,
        head_owner,
    })
}
