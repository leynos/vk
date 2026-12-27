//! Inbound adapter for GitHub comment URLs and CLI repository shorthand.
//!
//! This is the only reference parser that translates caller-supplied text
//! into a reply target. Domain operations consume the resulting `Reference`.

#[cfg(test)]
mod tests;

use super::{CommentKind, Reference};
use crate::identifiers::{CommentId, ResourceNumber};
use crate::ref_parser::DefaultRepo;
use crate::reply::Failure;
use crate::repo_slug::RepoSlug;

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
    let comment_id = CommentId::parse(positive_number(id)?)
        .ok_or_else(|| Failure::usage("invalid_reference"))?;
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
) -> Result<(RepoSlug, Option<ResourceNumber>), Failure> {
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
        Some(resource_number(positive_number(prefix)?)?)
    };
    let repo = default_repo
        .as_text()
        .ok_or_else(|| Failure::usage("repository_unavailable"))?;
    let repository =
        RepoSlug::parse(repo.as_ref()).ok_or_else(|| Failure::usage("invalid_reference"))?;
    Ok((repository, number))
}

/// Extract repository and issue number from an absolute GitHub URL.
fn parse_url_prefix(
    url: &url::Url,
    kind: CommentKind,
) -> Result<(RepoSlug, Option<ResourceNumber>), Failure> {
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
    let repository =
        RepoSlug::new(*owner, *name).ok_or_else(|| Failure::usage("invalid_reference"))?;
    Ok((repository, Some(resource_number(positive_number(number)?)?)))
}

/// Parse an owning issue or pull-request number within GitHub's GraphQL range.
fn resource_number(value: u64) -> Result<ResourceNumber, Failure> {
    ResourceNumber::parse(value).ok_or_else(|| Failure::usage("invalid_reference"))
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
