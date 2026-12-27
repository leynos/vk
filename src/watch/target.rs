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

use crate::github_app::auth::{PULL_REQUEST_PERMISSIONS, RUN_PERMISSIONS, TokenScope};
use crate::identifiers::ResourceNumber;
use crate::repo_slug::RepoSlug;

/// Resource paths a watch target may name.
pub(crate) const SUPPORTED_RESOURCES: &[&str] = &["pull", "actions/runs"];

/// The only host that serves watch targets.
const GITHUB_HOST: &str = "github.com";

/// A pull request identified by a canonical GitHub URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PullRequestTarget {
    /// Validated repository owner and name.
    pub(crate) repository: RepoSlug,
    /// Pull request number.
    pub(crate) number: ResourceNumber,
}

/// An Actions workflow run identified by a canonical GitHub URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunTarget {
    /// Validated repository owner and name.
    pub(crate) repository: RepoSlug,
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
            "https://{GITHUB_HOST}/{}/pull/{}",
            self.repository, self.number
        )
    }

    /// What a token must be able to read to watch this pull request.
    pub(crate) fn token_scope(&self) -> TokenScope<'_> {
        TokenScope {
            owner: &self.repository.owner,
            repo: &self.repository.name,
            permissions: PULL_REQUEST_PERMISSIONS,
        }
    }
}

impl RunTarget {
    /// The canonical URL of the run, without an attempt.
    pub(crate) fn url(&self) -> String {
        format!(
            "https://{GITHUB_HOST}/{}/actions/runs/{}",
            self.repository, self.run_id
        )
    }

    /// What a token must be able to read to watch this run.
    pub(crate) fn token_scope(&self) -> TokenScope<'_> {
        TokenScope {
            owner: &self.repository.owner,
            repo: &self.repository.name,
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
    let repository = RepoSlug::new(*owner, *repo).ok_or(TargetError::NotCanonical)?;
    match resource {
        ["pull", number] => parse_pull_target(repository, number),
        ["actions", "runs", run_id] => parse_run_target(repository, run_id, None),
        ["actions", "runs", run_id, "attempts", attempt] => {
            parse_run_target(repository, run_id, Some(attempt))
        }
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

/// Construct a pull-request target after checking its GraphQL number.
///
/// For example, `pull/7` supplies resource number 7, while `pull/0` is
/// rejected by the shared decimal parser.
fn parse_pull_target(repository: RepoSlug, number: &str) -> Result<Target, TargetError> {
    let number = ResourceNumber::parse(parse_number(number)?).ok_or(TargetError::InvalidNumber)?;
    Ok(Target::PullRequest(PullRequestTarget {
        repository,
        number,
    }))
}

/// Construct a run target with an optional named attempt.
///
/// For example, `runs/7/attempts/2` carries run 7 and attempt 2.
fn parse_run_target(
    repository: RepoSlug,
    run_id: &str,
    attempt: Option<&str>,
) -> Result<Target, TargetError> {
    Ok(Target::Run(RunTarget {
        repository,
        run_id: parse_number(run_id)?,
        attempt: attempt.map(parse_number).transpose()?,
    }))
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
