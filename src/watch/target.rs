//! Parse and validate the watch target URL.
//!
//! The first release accepts only canonical GitHub pull request URLs of the
//! form `https://github.com/OWNER/REPO/pull/NUMBER`. Parsing happens before
//! any credential is acquired, and a rejected resource path names the
//! accepted ones so a caller can correct the invocation without guessing.

use thiserror::Error;
use url::Url;

use super::auth::{PULL_REQUEST_PERMISSIONS, TokenScope};

/// Resource path segments a watch target may name.
pub(crate) const SUPPORTED_RESOURCES: &[&str] = &["pull"];

/// The only host that serves watch targets.
const GITHUB_HOST: &str = "github.com";

/// A pull request identified by a canonical GitHub URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PullRequestTarget {
    /// Account that owns the repository.
    pub(crate) owner: String,
    /// Repository name.
    pub(crate) repo: String,
    /// Pull request number.
    pub(crate) number: u64,
}

impl PullRequestTarget {
    /// What a token must be able to read to watch this pull request.
    pub(crate) fn token_scope(&self) -> TokenScope<'_> {
        TokenScope {
            owner: &self.owner,
            repo: &self.repo,
            permissions: PULL_REQUEST_PERMISSIONS,
        }
    }

    /// The canonical URL of the pull request.
    pub(crate) fn url(&self) -> String {
        format!(
            "https://{GITHUB_HOST}/{}/{}/pull/{}",
            self.owner, self.repo, self.number
        )
    }
}

/// Why a target URL was rejected.
#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub(crate) enum TargetError {
    /// The text is not an absolute `https://github.com/` URL.
    #[error("target must be a canonical https://github.com/OWNER/REPO/pull/NUMBER URL")]
    NotCanonical,
    /// The URL names a resource kind watch cannot observe.
    #[error("unsupported resource path '{found}'; supported: {}", SUPPORTED_RESOURCES.join(", "))]
    UnsupportedResource {
        /// Resource segment found in the URL, sanitized for display.
        found: String,
    },
    /// The pull request number is not a positive integer.
    #[error("pull request number must be a positive integer")]
    InvalidNumber,
}

/// Parse a canonical pull request URL.
///
/// # Errors
///
/// Returns a [`TargetError`] when the URL is not canonical, names an
/// unsupported resource, or carries an invalid number.
///
/// # Examples
///
/// ```ignore
/// let target = parse_target("https://github.com/leynos/vk/pull/7")?;
/// assert_eq!(target.number, 7);
/// ```
pub(crate) fn parse_target(text: &str) -> Result<PullRequestTarget, TargetError> {
    let url = Url::parse(text).map_err(|_| TargetError::NotCanonical)?;
    if !is_canonical_origin(&url) {
        return Err(TargetError::NotCanonical);
    }
    let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
    let [owner, repo, resource, number] = segments.as_slice() else {
        return Err(TargetError::NotCanonical);
    };
    if !is_name(owner) || !is_name(repo) {
        return Err(TargetError::NotCanonical);
    }
    if !SUPPORTED_RESOURCES.contains(resource) {
        return Err(TargetError::UnsupportedResource {
            found: super::sanitize::for_display(resource),
        });
    }
    let number = parse_number(number)?;
    Ok(PullRequestTarget {
        owner: (*owner).to_owned(),
        repo: (*repo).to_owned(),
        number,
    })
}

/// Return true when the URL is a bare `https://github.com` origin and path.
fn is_canonical_origin(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(GITHUB_HOST)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

/// Return true for a plausible GitHub owner or repository name.
fn is_name(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
}

/// Parse a decimal pull request number without a sign or leading zero.
fn parse_number(text: &str) -> Result<u64, TargetError> {
    let is_plain_decimal =
        !text.starts_with('0') && text.chars().all(|character| character.is_ascii_digit());
    if !is_plain_decimal {
        return Err(TargetError::InvalidNumber);
    }
    text.parse().map_err(|_| TargetError::InvalidNumber)
}

#[cfg(test)]
mod tests {
    //! Tests for target URL parsing.

    use super::{PullRequestTarget, TargetError, parse_target};
    use rstest::rstest;

    #[test]
    fn parses_a_canonical_pull_request_url() {
        let target = parse_target("https://github.com/leynos/vk.rs/pull/123");
        assert_eq!(
            target,
            Ok(PullRequestTarget {
                owner: "leynos".to_owned(),
                repo: "vk.rs".to_owned(),
                number: 123,
            }),
            "a canonical URL should yield its owner, repository, and number"
        );
    }

    #[rstest]
    #[case::not_a_url("leynos/vk#7")]
    #[case::plain_http("http://github.com/leynos/vk/pull/7")]
    #[case::other_host("https://example.com/leynos/vk/pull/7")]
    #[case::lookalike_host("https://github.com.example.com/leynos/vk/pull/7")]
    #[case::api_host("https://api.github.com/repos/leynos/vk/pulls/7")]
    #[case::credentials("https://user:secret@github.com/leynos/vk/pull/7")]
    #[case::port("https://github.com:8443/leynos/vk/pull/7")]
    #[case::query("https://github.com/leynos/vk/pull/7?w=1")]
    #[case::fragment("https://github.com/leynos/vk/pull/7#discussion_r1")]
    #[case::extra_segment("https://github.com/leynos/vk/pull/7/files")]
    #[case::trailing_slash("https://github.com/leynos/vk/pull/7/")]
    #[case::missing_number("https://github.com/leynos/vk/pull")]
    #[case::odd_owner("https://github.com/ley%20nos/vk/pull/7")]
    fn rejects_non_canonical_urls(#[case] text: &str) {
        assert_eq!(
            parse_target(text),
            Err(TargetError::NotCanonical),
            "{text} is not a canonical pull request URL"
        );
    }

    #[rstest]
    #[case::issue("https://github.com/leynos/vk/issues/7", "issues")]
    #[case::run("https://github.com/leynos/vk/actions/7", "actions")]
    fn names_supported_resources_when_one_is_unsupported(#[case] text: &str, #[case] found: &str) {
        let error = parse_target(text).expect_err("unsupported resource is rejected");
        assert_eq!(
            error,
            TargetError::UnsupportedResource {
                found: found.to_owned()
            },
            "the rejected segment should be reported"
        );
        assert!(
            error.to_string().contains("supported: pull"),
            "the message must enumerate accepted resources: {error}"
        );
    }

    #[rstest]
    #[case::zero("https://github.com/leynos/vk/pull/0")]
    #[case::leading_zero("https://github.com/leynos/vk/pull/007")]
    #[case::word("https://github.com/leynos/vk/pull/latest")]
    #[case::overflow("https://github.com/leynos/vk/pull/99999999999999999999999")]
    fn rejects_invalid_numbers(#[case] text: &str) {
        assert_eq!(
            parse_target(text),
            Err(TargetError::InvalidNumber),
            "{text} carries an invalid pull request number"
        );
    }
}
