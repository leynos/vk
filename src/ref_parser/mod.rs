//! Parse pull request and issue references into repository and number pairs, optionally including discussion comment IDs.

use crate::VkError;
use std::borrow::Cow;
use std::path::Path;

mod git;
mod parse;
#[cfg(test)]
mod tests;

pub(crate) use git::{current_branch_impl, repo_from_fetch_head_impl, repo_from_origin_impl};

use parse::{ResourceType, parse_discussion_fragment, parse_reference};
pub use parse::{parse_fragment_only, parse_repo_str};

/// Fragment prefix for discussion comment IDs in GitHub URLs.
const DISCUSSION_FRAGMENT: &str = "#discussion_r";

/// A parsed GitHub repository owner and name.
#[derive(Debug, Clone)]
pub struct RepoInfo {
    /// Repository owner or organization.
    pub owner: String,
    /// Repository name.
    pub name: String,
}

/// Optional default repository for resolving bare numeric references.
///
/// When parsing a bare number (e.g., "42"), the default repository provides
/// the owner/repo context. If not provided, falls back to `FETCH_HEAD`, then
/// `origin`, for numeric refs.
#[derive(Debug, Clone, Copy)]
pub struct DefaultRepo<'a>(DefaultRepoValue<'a>);

/// Preserve raw defaults for public parsers while commands carry validated data.
#[derive(Debug, Clone, Copy)]
enum DefaultRepoValue<'a> {
    /// A default supplied to a public parser as text.
    Raw(Option<&'a str>),
    /// A default validated at the command boundary.
    Parsed(&'a RepoInfo),
}

impl<'a> DefaultRepo<'a> {
    /// Carry the command boundary's parsed repository without parsing it again.
    pub(crate) fn parsed(repo: Option<&'a RepoInfo>) -> Self {
        repo.map_or(Self(DefaultRepoValue::Raw(None)), |repo| {
            Self(DefaultRepoValue::Parsed(repo))
        })
    }

    /// Render a default for the dedicated reply parser when it needs text.
    pub(crate) fn as_text(self) -> Option<Cow<'a, str>> {
        match self.0 {
            DefaultRepoValue::Raw(repo) => repo.map(Cow::Borrowed),
            DefaultRepoValue::Parsed(repo) => {
                Some(Cow::Owned(format!("{}/{}", repo.owner, repo.name)))
            }
        }
    }
}

impl<'a> From<Option<&'a str>> for DefaultRepo<'a> {
    fn from(opt: Option<&'a str>) -> Self {
        Self(DefaultRepoValue::Raw(opt))
    }
}

impl<'a> From<&'a str> for DefaultRepo<'a> {
    fn from(s: &'a str) -> Self {
        Self(DefaultRepoValue::Raw(Some(s)))
    }
}

/// Resolve the selected default or discover a repository from Git.
///
/// An invalid explicit default is an error. Only an absent default permits
/// fallback to `FETCH_HEAD`, then `origin`.
///
/// # Errors
///
/// Returns [`VkError::InvalidRef`] for invalid public-parser text or
/// [`VkError::RepoNotFound`] when Git cannot identify a repository.
pub(crate) fn resolve_repository(
    default_repo: DefaultRepo<'_>,
    dir: Option<&Path>,
) -> Result<RepoInfo, VkError> {
    let explicit = match default_repo.0 {
        DefaultRepoValue::Parsed(repo) => Some(repo.clone()),
        DefaultRepoValue::Raw(Some(text)) => Some(parse_repo_str(text).ok_or(VkError::InvalidRef)?),
        DefaultRepoValue::Raw(None) => None,
    };
    if let Some(repo) = explicit {
        tracing::debug!(owner = %repo.owner, name = %repo.name, "resolved repo from --repo");
        return Ok(repo);
    }
    repo_from_fetch_head_impl(dir)
        .inspect(|repo| {
            tracing::debug!(owner = %repo.owner, name = %repo.name, "resolved repo from FETCH_HEAD");
        })
        .or_else(|| {
            repo_from_origin_impl(dir).inspect(|repo| {
                tracing::debug!(owner = %repo.owner, name = %repo.name, "resolved repo from origin remote");
            })
        })
        .ok_or(VkError::RepoNotFound)
}

/// Parse an issue reference into repository and issue number.
///
/// Accepts either a full GitHub issue URL or a bare issue number (using
/// `default_repo` for context, falling back to `FETCH_HEAD`, then `origin`,
/// for numeric refs).
///
/// # Arguments
///
/// * `input` - Issue reference: full URL (`https://github.com/o/r/issues/42`)
///   or bare number (`42`).
/// * `default_repo` - Optional `owner/repo` string for bare number resolution.
///
/// # Examples
///
/// ```
/// # use vk::ref_parser::parse_issue_reference;
/// let (repo, number) = parse_issue_reference(
///     "https://github.com/owner/repo/issues/42",
///     None,
/// ).expect("valid issue URL");
/// assert_eq!(repo.owner, "owner");
/// assert_eq!(repo.name, "repo");
/// assert_eq!(number, 42);
/// ```
///
/// # Errors
///
/// Returns [`VkError::InvalidRef`] for malformed input,
/// [`VkError::RepoNotFound`] when a bare number is provided without a
/// resolvable repository, or [`VkError::WrongResourceType`] when the URL
/// points to a pull request instead of an issue.
pub fn parse_issue_reference<'a>(
    input: &str,
    default_repo: impl Into<DefaultRepo<'a>>,
) -> Result<(RepoInfo, u64), VkError> {
    parse_reference(input, default_repo.into(), ResourceType::Issues, None)
}

/// Parse a pull request reference into repository and PR number.
///
/// Accepts either a full GitHub pull request URL or a bare PR number (using
/// `default_repo` for context, falling back to `FETCH_HEAD`, then `origin`,
/// for numeric refs).
///
/// # Arguments
///
/// * `input` - PR reference: full URL (`https://github.com/o/r/pull/42`)
///   or bare number (`42`).
/// * `default_repo` - Optional `owner/repo` string for bare number resolution.
///
/// # Examples
///
/// ```
/// # use vk::ref_parser::parse_pr_reference;
/// let (repo, number) = parse_pr_reference(
///     "https://github.com/owner/repo/pull/42",
///     None,
/// ).expect("valid PR URL");
/// assert_eq!(repo.owner, "owner");
/// assert_eq!(repo.name, "repo");
/// assert_eq!(number, 42);
/// ```
///
/// # Errors
///
/// Returns [`VkError::InvalidRef`] for malformed input,
/// [`VkError::RepoNotFound`] when a bare number is provided without a
/// resolvable repository, or [`VkError::WrongResourceType`] when the URL
/// points to an issue instead of a pull request.
pub fn parse_pr_reference<'a>(
    input: &str,
    default_repo: impl Into<DefaultRepo<'a>>,
) -> Result<(RepoInfo, u64), VkError> {
    parse_reference(input, default_repo.into(), ResourceType::PullRequest, None)
}

/// Parse a pull request reference with an optional discussion fragment.
///
/// Accepts either a full GitHub URL or a bare number (using `default_repo`),
/// and an optional `#discussion_r` fragment. Returns the repository, pull
/// request number, and `Some(comment_id)` when a valid fragment is present.
///
/// # Examples
///
/// ```
/// # use vk::ref_parser::parse_pr_thread_reference;
/// let (repo, number, comment) = parse_pr_thread_reference("https://github.com/o/r/pull/1#discussion_r2", None)
///     .expect("valid reference");
/// assert_eq!(repo.owner, "o");
/// assert_eq!(repo.name, "r");
/// assert_eq!(number, 1);
/// assert_eq!(comment, Some(2));
/// ```
///
/// # Errors
///
/// Returns [`VkError::InvalidRef`] when the fragment is present but empty or
/// non-numeric, or when the input is not a valid pull request reference.
pub fn parse_pr_thread_reference<'a>(
    input: &str,
    default_repo: impl Into<DefaultRepo<'a>>,
) -> Result<(RepoInfo, u64, Option<u64>), VkError> {
    let (base, comment) = parse_discussion_fragment(input)?;
    let (repo, number) = parse_pr_reference(base, default_repo)?;
    Ok((repo, number, comment))
}

/// Check if input is a bare discussion fragment (e.g., `#discussion_r123`).
///
/// Returns `true` when the input starts with `#discussion_r`, indicating a
/// fragment-only reference that requires PR auto-detection.
///
/// # Examples
///
/// ```
/// # use vk::ref_parser::is_fragment_only;
/// assert!(is_fragment_only("#discussion_r123"));
/// assert!(!is_fragment_only("42#discussion_r123"));
/// assert!(!is_fragment_only("https://github.com/o/r/pull/1#discussion_r123"));
/// ```
pub fn is_fragment_only(input: &str) -> bool {
    input.starts_with(DISCUSSION_FRAGMENT)
}
