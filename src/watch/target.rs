//! Parse and validate the watch target URL.
//!
//! Watch accepts canonical GitHub URLs for a pull request
//! (`https://github.com/OWNER/REPO/pull/NUMBER`) and for an Actions workflow
//! run (`https://github.com/OWNER/REPO/actions/runs/ID`, optionally followed
//! by `/attempts/N`). Parsing happens before any credential is acquired, and
//! a rejected resource path names the accepted ones so a caller can correct
//! the invocation without guessing.

use thiserror::Error;
use url::Url;

use super::auth::{PULL_REQUEST_PERMISSIONS, RUN_PERMISSIONS, TokenScope};

/// Resource paths a watch target may name.
pub(crate) const SUPPORTED_RESOURCES: &[&str] = &["pull", "actions/runs"];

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

/// An Actions workflow run identified by a canonical GitHub URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunTarget {
    /// Account that owns the repository.
    pub(crate) owner: String,
    /// Repository name.
    pub(crate) repo: String,
    /// Workflow run ID.
    pub(crate) run_id: u64,
    /// Attempt the URL names; `None` pins whichever attempt is read first.
    pub(crate) attempt: Option<u64>,
}

/// What a watch observes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// The checks of a pull request revision.
    PullRequest(PullRequestTarget),
    /// One attempt of a workflow run.
    Run(RunTarget),
}

impl PullRequestTarget {
    /// The canonical URL of the pull request.
    pub(crate) fn url(&self) -> String {
        format!(
            "https://{GITHUB_HOST}/{}/{}/pull/{}",
            self.owner, self.repo, self.number
        )
    }

    /// What a token must be able to read to watch this pull request.
    pub(crate) fn token_scope(&self) -> TokenScope<'_> {
        TokenScope {
            owner: &self.owner,
            repo: &self.repo,
            permissions: PULL_REQUEST_PERMISSIONS,
        }
    }
}

impl RunTarget {
    /// The canonical URL of the run, without an attempt.
    pub(crate) fn url(&self) -> String {
        format!(
            "https://{GITHUB_HOST}/{}/{}/actions/runs/{}",
            self.owner, self.repo, self.run_id
        )
    }

    /// What a token must be able to read to watch this run.
    pub(crate) fn token_scope(&self) -> TokenScope<'_> {
        TokenScope {
            owner: &self.owner,
            repo: &self.repo,
            permissions: RUN_PERMISSIONS,
        }
    }
}

impl Target {
    /// The canonical URL of the target.
    pub(crate) fn url(&self) -> String {
        match self {
            Self::PullRequest(pull_request) => pull_request.url(),
            Self::Run(run) => run.url(),
        }
    }

    /// What a token must be able to read to watch this target.
    pub(crate) fn token_scope(&self) -> TokenScope<'_> {
        match self {
            Self::PullRequest(pull_request) => pull_request.token_scope(),
            Self::Run(run) => run.token_scope(),
        }
    }

    /// Stable name of the target kind used in documents.
    pub(crate) const fn kind(&self) -> &'static str {
        match self {
            Self::PullRequest(_) => "pull_request",
            Self::Run(_) => "workflow_run",
        }
    }
}

/// Why a target URL was rejected.
#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub(crate) enum TargetError {
    /// The text is not an absolute `https://github.com/` URL of a known shape.
    #[error(
        "target must be a canonical https://github.com/OWNER/REPO/pull/NUMBER or \
         https://github.com/OWNER/REPO/actions/runs/ID URL"
    )]
    NotCanonical,
    /// The URL names a resource kind watch cannot observe.
    #[error("unsupported resource path '{found}'; supported: {}", SUPPORTED_RESOURCES.join(", "))]
    UnsupportedResource {
        /// Resource segment found in the URL, sanitized for display.
        found: String,
    },
    /// A pull request number, run ID, or attempt is not a positive integer.
    #[error("pull request numbers, run IDs, and attempts must be positive integers")]
    InvalidNumber,
}

/// Parse a canonical pull request or workflow run URL.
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
/// assert_eq!(target.kind(), "pull_request");
/// ```
pub(crate) fn parse_target(text: &str) -> Result<Target, TargetError> {
    let url = Url::parse(text).map_err(|_| TargetError::NotCanonical)?;
    if !is_canonical_origin(&url) {
        return Err(TargetError::NotCanonical);
    }
    let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
    let [owner, repo, resource @ ..] = segments.as_slice() else {
        return Err(TargetError::NotCanonical);
    };
    if !is_name(owner) || !is_name(repo) {
        return Err(TargetError::NotCanonical);
    }
    let (owner, repo) = ((*owner).to_owned(), (*repo).to_owned());
    match resource {
        ["pull", number] => Ok(Target::PullRequest(PullRequestTarget {
            owner,
            repo,
            number: Some(parse_number(number)?)
                .filter(|n| crate::api::scalars::graphql_number(*n).is_some())
                .ok_or(TargetError::InvalidNumber)?,
        })),
        ["actions", "runs", run_id] => Ok(Target::Run(RunTarget {
            owner,
            repo,
            run_id: parse_number(run_id)?,
            attempt: None,
        })),
        ["actions", "runs", run_id, "attempts", attempt] => Ok(Target::Run(RunTarget {
            owner,
            repo,
            run_id: parse_number(run_id)?,
            attempt: Some(parse_number(attempt)?),
        })),
        // Any other path under `actions` is a malformed run URL, not a
        // different resource: the canonical shape is the useful answer.
        ["actions", ..] => Err(TargetError::NotCanonical),
        // A path of the right length for a pull request that names some
        // other resource: say which resources are understood.
        [other, _] => Err(TargetError::UnsupportedResource {
            found: super::sanitize::for_display(other),
        }),
        _ => Err(TargetError::NotCanonical),
    }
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

/// Parse a decimal number without a sign or leading zero.
fn parse_number(text: &str) -> Result<u64, TargetError> {
    let is_plain_decimal =
        !text.starts_with('0') && text.chars().all(|character| character.is_ascii_digit());
    if !is_plain_decimal {
        return Err(TargetError::InvalidNumber);
    }
    text.parse().map_err(|_| TargetError::InvalidNumber)
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
