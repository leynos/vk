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
use crate::repo_segment::is_valid_segment;

/// Match the owner and repository components of a GitHub URL or remote.
pub(super) static GITHUB_RE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"github\.com[/:](?P<owner>[^/]+)/(?P<repo>[^/]+)"));

/// Remove the optional `.git` suffix from a repository name.
pub(super) fn strip_git_suffix(name: &str) -> &str {
    name.strip_suffix(".git").unwrap_or(name)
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
    pub(super) fn allowed_segments(self) -> &'static [&'static str] {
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
    let name = strip_git_suffix(repo_part);
    if !is_valid_segment(owner) || !is_valid_segment(name) {
        return Err(VkError::InvalidRef);
    }
    let repo = RepoInfo {
        owner: owner.into(),
        name: name.into(),
    };
    Ok((repo, number))
}

/// Resolve the repository for a bare-number reference.
///
/// An explicit default repository is validated and never falls back to Git.
/// Without one, `FETCH_HEAD` takes precedence over `origin` because in fork
/// workflows it identifies the upstream repository while `origin` points at
/// the user's fork. `origin` is the last resort for a fresh worktree where
/// `FETCH_HEAD` has not yet been written.
///
/// Each `.inspect(...)` fires only when its `Option` is `Some`, so exactly one
/// `debug!` runs and it identifies the winning source. Mirrors the
/// instrumentation on `resolve_branch_and_repo` so diagnostics for bare-number
/// references stay symmetrical with branch-based PR detection.
///
/// # Errors
///
/// Returns [`VkError::InvalidRef`] when an explicit default repository is
/// invalid, or [`VkError::RepoNotFound`] when no Git-derived repository exists.
fn resolve_bare_repo(default_repo: DefaultRepo, dir: Option<&Path>) -> Result<RepoInfo, VkError> {
    match default_repo.as_option() {
        Some(text) => {
            let repo = parse_repo_str(text).ok_or(VkError::InvalidRef)?;
            tracing::debug!(repo = %format_repo(&repo), "resolved repo from --repo");
            Ok(repo)
        }
        None => super::repo_from_fetch_head_impl(dir)
            .inspect(|r| {
                tracing::debug!(repo = %format_repo(r), "resolved repo from FETCH_HEAD");
            })
            .or_else(|| {
                super::repo_from_origin_impl(dir).inspect(|r| {
                    tracing::debug!(repo = %format_repo(r), "resolved repo from origin remote");
                })
            })
            .ok_or(VkError::RepoNotFound),
    }
}

/// Parse a full URL or bare number into a repository and resource number.
///
/// Git lookups for a bare number run in `dir` when it is `Some`, otherwise in
/// the process working directory. An invalid explicit default repository is
/// reported as [`VkError::InvalidRef`] instead of falling back to Git.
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
        return Ok((resolve_bare_repo(default_repo, dir)?, number));
    }
    Err(VkError::InvalidRef)
}

/// Parse a repository string into owner and name components.
///
/// Accepts GitHub URLs (`github.com[/:]owner/repo[.git]`) or short format
/// (`owner/repo`).
///
/// # Examples
///
/// ```
/// # use vk::ref_parser::parse_repo_str;
/// let repo = parse_repo_str("owner/repo").expect("valid owner/repo string");
/// assert_eq!(repo.owner, "owner");
/// assert_eq!(repo.name, "repo");
/// ```
pub fn parse_repo_str(repo: &str) -> Option<RepoInfo> {
    let re = GITHUB_RE.as_ref().ok()?;
    let Some(caps) = re.captures(repo) else {
        return parse_short_repo(RepoText::new(repo));
    };
    repo_from_captures(&caps)
}

/// Raw repository text before owner and name parsing.
#[derive(Clone, Copy)]
struct RepoText<'a>(&'a str);

impl<'a> RepoText<'a> {
    /// Borrow `text` as repository input.
    const fn new(text: &'a str) -> Self {
        Self(text)
    }
}

/// Build a validated repository pair from a URL regex match.
fn repo_from_captures(captures: &regex::Captures<'_>) -> Option<RepoInfo> {
    let owner = captures.name("owner")?.as_str().to_owned();
    let name = strip_git_suffix(captures.name("repo")?.as_str()).to_owned();
    validated_repo(RepoInfo { owner, name })
}

/// Parse the short `owner/repo` form, which must contain exactly one slash.
fn parse_short_repo(repo: RepoText<'_>) -> Option<RepoInfo> {
    if repo.0.chars().filter(|&c| c == '/').count() != 1 {
        return None;
    }
    let (owner, name_part) = repo.0.split_once('/')?;
    validated_repo(RepoInfo {
        owner: owner.to_owned(),
        name: strip_git_suffix(name_part).to_owned(),
    })
}

/// Keep a repository pair only when both path segments are safe to use.
fn validated_repo(repo: RepoInfo) -> Option<RepoInfo> {
    if !crate::repo_segment::is_valid_segment(&repo.owner)
        || !crate::repo_segment::is_valid_segment(&repo.name)
    {
        return None;
    }
    Some(repo)
}

/// Parse a discussion fragment from the input, returning the base string and optional comment ID.
///
/// If the input contains `#discussion_r`, splits at that point and parses the numeric ID.
/// Returns the base URL/reference and `Some(comment_id)` when a valid fragment is present,
/// or the original input and `None` when no fragment exists.
pub(super) fn parse_discussion_fragment(input: &str) -> Result<(&str, Option<u64>), VkError> {
    match input.split_once(DISCUSSION_FRAGMENT) {
        Some((base, id)) if !id.is_empty() => {
            let cid = id.parse().map_err(|_| VkError::InvalidRef)?;
            Ok((base, Some(cid)))
        }
        Some(_) => Err(VkError::InvalidRef),
        None => Ok((input, None)),
    }
}

/// Extract the comment ID from a fragment-only input.
///
/// # Examples
///
/// ```
/// # use vk::ref_parser::parse_fragment_only;
/// assert_eq!(parse_fragment_only("#discussion_r123").expect("valid fragment"), 123);
/// ```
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
