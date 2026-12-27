//! Parse pull request and issue references into repository and number pairs, optionally including discussion comment IDs.

/// Invalid user input or an unavailable local Git reference.
#[derive(Debug, thiserror::Error)]
pub enum ReferenceError {
    /// Neither the reference nor Git supplies a repository.
    #[error("unable to determine repository")]
    RepoNotFound,
    /// Resource number or fragment cannot be parsed.
    #[error("invalid reference")]
    InvalidRef,
    /// Branch detection requires an attached head.
    #[error("cannot auto-detect PR: repository is in detached HEAD state")]
    DetachedHead,
    /// The supplied URL names a different resource.
    #[error("expected URL path segment in {expected:?}, found '{found}'")]
    WrongResourceType {
        /// Supported resource path segments.
        expected: &'static [&'static str],
        /// Segment present in the reference.
        found: Box<str>,
    },
}

mod git;
mod parse;
#[cfg(test)]
mod tests;

pub(crate) use git::{current_branch_impl, repo_from_fetch_head_impl, repo_from_origin_impl};

use parse::{GITHUB_RE, ResourceType, parse_reference, strip_git_suffix};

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
pub struct DefaultRepo<'a>(Option<&'a str>);

impl<'a> DefaultRepo<'a> {
    /// Create a default repository reference from an owner/repo string.
    #[expect(dead_code, reason = "public API for callers to construct DefaultRepo")]
    pub fn new(repo: &'a str) -> Self {
        Self(Some(repo))
    }

    /// No default repository; will fall back to `FETCH_HEAD`, then `origin`,
    /// for numeric refs.
    #[expect(dead_code, reason = "public API for callers to construct DefaultRepo")]
    pub const fn none() -> Self {
        Self(None)
    }

    /// Get the inner `Option<&str>`.
    pub(crate) fn as_option(self) -> Option<&'a str> {
        self.0
    }
}

impl<'a> From<Option<&'a str>> for DefaultRepo<'a> {
    fn from(opt: Option<&'a str>) -> Self {
        Self(opt)
    }
}

impl<'a> From<&'a str> for DefaultRepo<'a> {
    fn from(s: &'a str) -> Self {
        Self(Some(s))
    }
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
        return parse_short_repo(repo);
    };
    let owner = caps.name("owner")?.as_str().to_owned();
    let name = strip_git_suffix(caps.name("repo")?.as_str()).to_owned();
    Some(RepoInfo { owner, name })
}

/// Parse the short `owner/repo` form, which must contain exactly one slash.
fn parse_short_repo(repo: &str) -> Option<RepoInfo> {
    if repo.chars().filter(|&c| c == '/').count() != 1 {
        return None;
    }
    let (owner, name_part) = repo.split_once('/')?;
    if owner.is_empty() || name_part.is_empty() {
        return None;
    }
    Some(RepoInfo {
        owner: owner.to_owned(),
        name: strip_git_suffix(name_part).to_owned(),
    })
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
/// Returns [`ReferenceError::InvalidRef`] for malformed input,
/// [`ReferenceError::RepoNotFound`] when a bare number is provided without a
/// resolvable repository, or [`ReferenceError::WrongResourceType`] when the URL
/// points to a pull request instead of an issue.
pub fn parse_issue_reference<'a>(
    input: &str,
    default_repo: impl Into<DefaultRepo<'a>>,
) -> Result<(RepoInfo, u64), ReferenceError> {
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
/// Returns [`ReferenceError::InvalidRef`] for malformed input,
/// [`ReferenceError::RepoNotFound`] when a bare number is provided without a
/// resolvable repository, or [`ReferenceError::WrongResourceType`] when the URL
/// points to an issue instead of a pull request.
pub fn parse_pr_reference<'a>(
    input: &str,
    default_repo: impl Into<DefaultRepo<'a>>,
) -> Result<(RepoInfo, u64), ReferenceError> {
    parse_reference(input, default_repo.into(), ResourceType::PullRequest, None)
}

/// Parse a discussion fragment from the input, returning the base string and optional comment ID.
///
/// If the input contains `#discussion_r`, splits at that point and parses the numeric ID.
/// Returns the base URL/reference and `Some(comment_id)` when a valid fragment is present,
/// or the original input and `None` when no fragment exists.
fn parse_discussion_fragment(input: &str) -> Result<(&str, Option<u64>), ReferenceError> {
    match input.split_once(DISCUSSION_FRAGMENT) {
        Some((base, id)) if !id.is_empty() => {
            let cid = id.parse().map_err(|_| ReferenceError::InvalidRef)?;
            Ok((base, Some(cid)))
        }
        Some(_) => Err(ReferenceError::InvalidRef),
        None => Ok((input, None)),
    }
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
/// Returns [`ReferenceError::InvalidRef`] when the fragment is present but empty or
/// non-numeric, or when the input is not a valid pull request reference.
pub fn parse_pr_thread_reference<'a>(
    input: &str,
    default_repo: impl Into<DefaultRepo<'a>>,
) -> Result<(RepoInfo, u64, Option<u64>), ReferenceError> {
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
/// Returns [`ReferenceError::InvalidRef`] if the fragment is malformed or the ID is
/// not a valid number.
pub fn parse_fragment_only(input: &str) -> Result<u64, ReferenceError> {
    let id_str = input
        .strip_prefix(DISCUSSION_FRAGMENT)
        .ok_or(ReferenceError::InvalidRef)?;
    if id_str.is_empty() {
        return Err(ReferenceError::InvalidRef);
    }
    id_str.parse().map_err(|_| ReferenceError::InvalidRef)
}
