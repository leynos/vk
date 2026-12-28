//! Internal parsing utilities.
//!
//! Contains helper functions and types for parsing GitHub references that are
//! not part of the public API.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use super::{DISCUSSION_FRAGMENT, DefaultRepo, RepoInfo};
use crate::VkError;

/// Match the owner and repository components of a GitHub URL or remote.
pub(super) static GITHUB_RE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"github\.com[/:](?P<owner>[^/]+)/(?P<repo>[^/]+)"));

/// Remove the optional `.git` suffix from a repository name.
pub(super) fn strip_git_suffix(name: &str) -> &str {
    name.strip_suffix(".git").unwrap_or(name)
}

/// Parse a GitHub URL or `owner/repo` string into repository components.
///
/// # Examples
///
/// `owner/repo` selects repository `repo` under `owner`.
pub fn parse_repo_str(repo: &str) -> Option<RepoInfo> {
    let re = GITHUB_RE.as_ref().ok()?;
    let Some(caps) = re.captures(repo) else {
        return parse_short_repo(RepoText(repo));
    };
    let owner = caps.name("owner")?.as_str().to_owned();
    let name = strip_git_suffix(caps.name("repo")?.as_str()).to_owned();
    Some(RepoInfo { owner, name })
}

/// Parse the short `owner/repo` form, which must contain exactly one slash.
fn parse_short_repo(repo: RepoText<'_>) -> Option<RepoInfo> {
    if repo.0.chars().filter(|&c| c == '/').count() != 1 {
        return None;
    }
    let (owner, name_part) = repo.0.split_once('/')?;
    if owner.is_empty() || name_part.is_empty() {
        return None;
    }
    Some(RepoInfo {
        owner: owner.to_owned(),
        name: strip_git_suffix(name_part).to_owned(),
    })
}

/// Raw repository text before parsing an owner and repository name.
#[derive(Clone, Copy)]
struct RepoText<'a>(&'a str);

/// A full reference with an optional discussion fragment.
#[derive(Clone, Copy)]
pub(super) struct DiscussionReference<'a>(pub(super) &'a str);

/// Split a discussion fragment from the reference and parse its comment ID.
pub(super) fn parse_discussion_fragment(
    input: DiscussionReference<'_>,
) -> Result<(&str, Option<u64>), VkError> {
    match input.0.split_once(DISCUSSION_FRAGMENT) {
        Some((base, id)) if !id.is_empty() => {
            let cid = id.parse().map_err(|_| VkError::InvalidRef)?;
            Ok((base, Some(cid)))
        }
        Some(_) => Err(VkError::InvalidRef),
        None => Ok((input.0, None)),
    }
}

/// Extract the comment ID from a fragment-only input.
///
/// # Examples
///
/// `#discussion_r123` yields comment number 123.
///
/// # Errors
///
/// Returns [`VkError::InvalidRef`] if the fragment is malformed or the ID is
/// not a valid number.
pub fn parse_fragment_only(input: &str) -> Result<u64, VkError> {
    let id_str = input
        .strip_prefix(DISCUSSION_FRAGMENT)
        .ok_or(VkError::InvalidRef)?;
    if id_str.is_empty() {
        return Err(VkError::InvalidRef);
    }
    id_str.parse().map_err(|_| VkError::InvalidRef)
}

/// Render a [`RepoInfo`] as `owner/name` for trace events.
fn format_repo(repo: &RepoInfo) -> String {
    format!("{}/{}", repo.owner, repo.name)
}

/// GitHub resource kind accepted by a reference parser.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum ResourceType {
    /// An issue reference.
    Issues,
    /// A pull-request reference.
    PullRequest,
}

impl ResourceType {
    /// Return URL path segments valid for this resource kind.
    pub(super) const fn allowed_segments(self) -> &'static [&'static str] {
        match self {
            Self::Issues => &["issues", "issue"],
            Self::PullRequest => &["pull", "pulls"],
        }
    }
}

/// Parse a full GitHub URL for the requested resource kind.
pub(super) fn parse_github_url(
    input: &str,
    resource: ResourceType,
) -> Option<Result<(RepoInfo, u64), VkError>> {
    let url = Url::parse(input).ok()?;
    if url.host_str()? != "github.com" {
        return None;
    }
    let parts: Vec<_> = url.path_segments()?.collect();
    match parts.as_slice() {
        [owner, repo_part, segment, number_str, ..] => Some(parse_url_resource(
            [owner, repo_part, segment, number_str],
            resource,
        )),
        _ => Some(Err(VkError::InvalidRef)),
    }
}

/// Validate the `[owner, repo, segment, number]` path segments of a GitHub URL.
fn parse_url_resource(
    [owner, repo_part, segment, number_str]: [&str; 4],
    resource: ResourceType,
) -> Result<(RepoInfo, u64), VkError> {
    if !resource.allowed_segments().contains(&segment) {
        return Err(VkError::WrongResourceType {
            expected: resource.allowed_segments(),
            found: segment.into(),
        });
    }
    let number = number_str.parse().map_err(|_| VkError::InvalidRef)?;
    let repo = RepoInfo {
        owner: owner.into(),
        name: strip_git_suffix(repo_part).into(),
    };
    Ok((repo, number))
}

/// Parse a full URL or bare number into a repository and resource number.
///
/// Git lookups for a bare number run in `dir` when it is `Some`, otherwise in
/// the process working directory.
pub(super) fn parse_reference(
    input: &str,
    default_repo: DefaultRepo,
    resource_type: ResourceType,
    dir: Option<&Path>,
) -> Result<(RepoInfo, u64), VkError> {
    if let Some(res) = parse_github_url(input, resource_type) {
        return res;
    }
    if let Ok(number) = input.parse::<u64>() {
        // `origin` is a last-resort fallback: it covers fresh worktrees where
        // `FETCH_HEAD` has not yet been written. `FETCH_HEAD` still takes
        // precedence because in fork workflows it identifies the upstream
        // repository while `origin` points at the user's fork.
        //
        // Each `.inspect(...)` fires only when its `Option` is `Some`, so
        // exactly one `debug!` runs and it identifies the winning source.
        // Mirrors the instrumentation on `resolve_branch_and_repo` so
        // diagnostics for bare-number references stay symmetrical with
        // branch-based PR detection.
        let repo = default_repo
            .as_option()
            .and_then(parse_repo_str)
            .inspect(|r| {
                tracing::debug!(repo = %format_repo(r), "resolved repo from --repo");
            })
            .or_else(|| {
                super::repo_from_fetch_head_impl(dir).inspect(|r| {
                    tracing::debug!(repo = %format_repo(r), "resolved repo from FETCH_HEAD");
                })
            })
            .or_else(|| {
                super::repo_from_origin_impl(dir).inspect(|r| {
                    tracing::debug!(repo = %format_repo(r), "resolved repo from origin remote");
                })
            })
            .ok_or(VkError::RepoNotFound)?;
        return Ok((repo, number));
    }
    Err(VkError::InvalidRef)
}
