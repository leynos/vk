//! Parse comment links into a repository, optional issue number and comment ID.

use super::Failure;

/// GitHub comment family selected by its URL fragment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommentKind {
    /// Conversation comment on an issue or pull request.
    Issue,
    /// Review comment attached to a pull request diff.
    Inline,
}

/// The validated location of one existing GitHub comment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Reference {
    /// Repository owner and name.
    pub(crate) repository: String,
    /// Owning issue or pull request number.
    pub(crate) number: Option<u64>,
    /// GitHub comment identifier.
    pub(crate) comment_id: u64,
    /// Comment or document type.
    pub(crate) kind: CommentKind,
}

use crate::ref_parser::DefaultRepo;

/// Local owner and repository components validated as one path.
#[derive(Clone, Copy)]
struct RepositoryParts<'a> {
    /// GitHub login or organization name.
    owner: &'a str,
    /// Single repository path component.
    name: &'a str,
}

/// Parse a GitHub comment URL or fragment with an optional default repository.
///
/// # Examples
///
/// A fragment such as `12#discussion_r42` identifies review comment 42 of
/// pull request 12 when `acme/tool` is the default repository.
pub(crate) fn parse_reference(
    input: &str,
    default_repo: DefaultRepo<'_>,
) -> Result<Reference, Failure> {
    let (prefix, fragment) = input
        .split_once('#')
        .ok_or_else(|| Failure::usage("invalid_reference"))?;
    let (kind, id) = if let Some(id) = fragment.strip_prefix("discussion_r") {
        (CommentKind::Inline, id)
    } else if let Some(id) = fragment.strip_prefix("issuecomment-") {
        (CommentKind::Issue, id)
    } else {
        return Err(Failure::usage("invalid_reference"));
    };
    let comment_id = positive_number(id)?;
    let (repository, number) = parse_location(prefix, kind, default_repo)?;
    Ok(Reference {
        repository,
        number,
        comment_id,
        kind,
    })
}

/// Resolve either an absolute GitHub URL or an explicit repository plus fragment.
fn parse_location(
    prefix: &str,
    kind: CommentKind,
    default_repo: DefaultRepo<'_>,
) -> Result<(String, Option<u64>), Failure> {
    if prefix.starts_with("https://") {
        let url = url::Url::parse(prefix).map_err(|_| Failure::usage("invalid_reference"))?;
        if url.as_str() != prefix || !is_allowed_url(&url) {
            return Err(Failure::usage("invalid_reference"));
        }
        return parse_url_prefix(&url, kind);
    }
    let number = if prefix.is_empty() {
        None
    } else {
        Some(positive_number(prefix)?)
    };
    let repo = default_repo
        .as_option()
        .ok_or_else(|| Failure::usage("repository_unavailable"))?;
    Ok((validate_repository(repo)?, number))
}

/// Extract repository and issue number from an absolute GitHub URL.
fn parse_url_prefix(url: &url::Url, kind: CommentKind) -> Result<(String, Option<u64>), Failure> {
    let parts: Vec<_> = url
        .path_segments()
        .ok_or_else(|| Failure::usage("invalid_reference"))?
        .collect();
    let [owner, name, path_kind, number, ..] = parts.as_slice() else {
        return Err(Failure::usage("invalid_reference"));
    };
    if !matches_resource(kind, path_kind) {
        return Err(Failure::usage("invalid_reference"));
    }
    let repository = validate_repository(&format!("{owner}/{name}"))?;
    Ok((repository, Some(positive_number(number)?)))
}

/// A review comment always belongs to a pull request.
fn matches_resource(kind: CommentKind, path_kind: &str) -> bool {
    match kind {
        CommentKind::Issue => matches!(path_kind, "pull" | "pulls" | "issue" | "issues"),
        CommentKind::Inline => matches!(path_kind, "pull" | "pulls"),
    }
}

/// Check URL authority and query fields before accepting a public permalink.
fn is_allowed_url(url: &url::Url) -> bool {
    url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
}

/// Parse a nonzero decimal identifier.
fn positive_number(input: &str) -> Result<u64, Failure> {
    if input.is_empty() || !input.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Failure::usage("invalid_reference"));
    }
    input
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Failure::usage("invalid_reference"))
}

/// Reject malformed owner and repository path segments.
fn validate_repository(input: &str) -> Result<String, Failure> {
    let (owner, name) = input
        .split_once('/')
        .ok_or_else(|| Failure::usage("invalid_reference"))?;
    if !is_valid_repository(RepositoryParts { owner, name }) {
        return Err(Failure::usage("invalid_reference"));
    }
    Ok(input.to_owned())
}

/// Check both path segments without permitting traversal or extra separators.
fn is_valid_repository(parts: RepositoryParts<'_>) -> bool {
    let RepositoryParts { owner, name } = parts;
    !owner.is_empty()
        && !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.contains('/')
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
