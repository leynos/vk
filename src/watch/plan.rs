//! Validate merged arguments into an executable watch plan.
//!
//! Validation runs before any credential is acquired, so an invalid
//! invocation costs no network request and can never leak a token into a
//! diagnostic.

use std::time::Duration;

use crate::cli_common::duration::DurationError;
use thiserror::Error;

use super::auth::{AuthError, REQUIRED_CHECKS_PERMISSIONS, TokenScope};
use super::diagnostic::Diagnostic;
use super::outcome::requirements_unavailable;
use super::reducer::{HeadPolicy, PolicyLoss};
use super::target::{SUPPORTED_RESOURCES, Target, TargetError};

/// Validated transport preference for a watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportPolicy {
    /// Prefer a stream where supported.
    Auto,
    /// Require an event stream.
    Sse,
    /// Read periodically without a stream.
    Poll,
}
/// Validated colour preference for a watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorPolicy {
    /// Follow terminal and environment settings.
    Auto,
    /// Use colour even in pipes.
    Always,
    /// Emit plain output.
    Never,
}

/// Check records displayed when `--limit` is absent.
pub(crate) const DEFAULT_LIMIT: u32 = 50;
/// Largest accepted `--limit`.
pub(crate) const MAX_LIMIT: u32 = 200;
/// Length of a full hexadecimal commit SHA.
const FULL_SHA_LENGTH: usize = 40;

/// A full, lower-case hexadecimal commit SHA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommitSha(String);

impl CommitSha {
    /// Parse a full 40-character hexadecimal SHA, normalizing its case.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let is_full_sha = text.len() == FULL_SHA_LENGTH
            && text.chars().all(|character| character.is_ascii_hexdigit());
        is_full_sha.then(|| Self(text.to_ascii_lowercase()))
    }

    /// The SHA as lower-case hexadecimal text.
    pub(crate) fn into_inner(self) -> String {
        self.0
    }
}

/// How the process frames its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputMode {
    /// Append-only transcript for a person.
    Human,
    /// One result document on stdout or one diagnostic document on stderr.
    Json,
}

impl OutputMode {
    /// Select the mode from the `--json` flag.
    pub(crate) const fn from_json_flag(is_json: bool) -> Self {
        if is_json { Self::Json } else { Self::Human }
    }
}

/// A validated watch invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchPlan(PlanInputs);

/// Expose validated fields for observation without allowing mutation.
impl std::ops::Deref for WatchPlan {
    type Target = PlanInputs;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Parsed options awaiting validation before they can drive a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlanInputs {
    /// Pull request or workflow run to observe.
    pub(crate) target: Target,
    /// What the observation does when the pull request head moves.
    pub(crate) head_policy: HeadPolicy,
    /// Whether the required-check set, rather than all observed checks, is
    /// evaluated.
    pub(crate) is_required_selection: bool,
    /// Requested transport policy.
    pub(crate) transport: TransportPolicy,
    /// Overall deadline.
    pub(crate) timeout: Duration,
    /// Maximum check records to display.
    pub(crate) limit: u32,
    /// Whether machine output is a stream of progress records ending in the
    /// result, instead of the result alone.
    pub(crate) is_stream: bool,
    /// Requested colour policy for the human transcript.
    pub(crate) color: ColorPolicy,
    /// Whether the human transcript must be undecorated.
    pub(crate) is_plain: bool,
}

/// A domain invariant rejected when building an observation plan.
#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub(crate) enum PlanError {
    /// A workflow run has no movable head or required-check selection.
    #[error("workflow runs cannot select pull request checks or head policy")]
    RunPolicy,
    /// The display limit is outside its supported range.
    #[error("display limit must be between 1 and {MAX_LIMIT}")]
    InvalidLimit,
}

/// Why an invocation was rejected before observation began.
#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub(crate) enum UsageError {
    /// A personal token was supplied on the command line.
    #[error(
        "--github-token cannot be used with watch: watch authenticates only as a GitHub App \
         installation"
    )]
    PersonalTokenConflict,
    /// The target URL is invalid.
    #[error(transparent)]
    Target(#[from] TargetError),
    /// `--expect-head` is not a full SHA.
    #[error("--expect-head requires a full 40-character hexadecimal commit SHA")]
    InvalidExpectHead,
    /// `--expect-head` and `--follow-head` were both given.
    #[error("--expect-head and --follow-head cannot be used together")]
    HeadPolicyConflict,
    /// An option that selects or follows a pull request revision was given
    /// for a workflow run.
    #[error("{flag} applies only to pull request targets")]
    PullRequestOnly {
        /// The option that does not apply.
        flag: &'static str,
    },
    /// `--stream` was given without `--json`.
    #[error("--stream requires --json")]
    StreamWithoutJson,
    /// `--timeout` is invalid.
    #[error("--timeout: {0}")]
    Timeout(#[from] DurationError),
    /// `--limit` is outside its range.
    #[error("--limit must be between 1 and {MAX_LIMIT}")]
    InvalidLimit,
}

impl UsageError {
    /// Stable machine-readable code for this rejection.
    pub(crate) const fn code(&self) -> &'static str {
        match self {
            Self::PersonalTokenConflict => "personal_token_conflict",
            Self::Target(TargetError::UnsupportedResource { .. }) => "unsupported_resource",
            Self::Target(_) => "invalid_target",
            Self::InvalidExpectHead => "invalid_expect_head",
            Self::HeadPolicyConflict => "argument_conflict",
            Self::PullRequestOnly { .. } => "pull_request_only_option",
            Self::StreamWithoutJson => "stream_requires_json",
            Self::Timeout(_) => "invalid_timeout",
            Self::InvalidLimit => "invalid_limit",
        }
    }
}

impl From<UsageError> for Diagnostic {
    fn from(error: UsageError) -> Self {
        let diagnostic = Self::usage(error.code(), error.to_string());
        if matches!(
            error,
            UsageError::Target(TargetError::UnsupportedResource { .. })
        ) {
            let accepted = SUPPORTED_RESOURCES.iter().map(|&name| name.to_owned());
            return diagnostic.with_accepted(accepted.collect());
        }
        diagnostic
    }
}

impl WatchPlan {
    /// Validate domain policy independently of command-line spelling.
    ///
    /// # Errors
    ///
    /// Returns [`PlanError`] for incompatible target policy or display limit.
    pub(crate) fn try_new(candidate: PlanInputs) -> Result<Self, PlanError> {
        if candidate.has_run_policy_conflict() {
            return Err(PlanError::RunPolicy);
        }
        if !(1..=MAX_LIMIT).contains(&candidate.limit) {
            return Err(PlanError::InvalidLimit);
        }
        Ok(Self(candidate))
    }
}

impl PlanInputs {
    /// Whether a run was given pull-request-only policy.
    fn has_run_policy_conflict(&self) -> bool {
        matches!(self.target, Target::Run(_))
            && (self.is_required_selection || self.head_policy != HeadPolicy::Pin(None))
    }
}

impl WatchPlan {
    /// What a token must be able to read for this watch.
    ///
    /// Required checks add the one permission that reads classic branch
    /// protection; no other watch asks for it.
    pub(crate) fn token_scope(&self) -> TokenScope<'_> {
        let scope = self.target.token_scope();
        if self.is_required_selection {
            TokenScope {
                permissions: REQUIRED_CHECKS_PERMISSIONS,
                ..scope
            }
        } else {
            scope
        }
    }

    /// Why the first token could not be had.
    ///
    /// For required checks, an installation refused the permission that
    /// reads the policy has a policy that cannot be read rather than a
    /// target that cannot be: the same pull request can still be watched
    /// without `--required`. A refusal of the target's own permissions
    /// keeps its meaning.
    pub(crate) fn authentication_diagnostic(&self, error: AuthError) -> Diagnostic {
        let target_needs = self.target.token_scope().permissions;
        match error {
            AuthError::PermissionsUnavailable { permissions }
                if self.is_required_selection && permissions != target_needs =>
            {
                requirements_unavailable(PolicyLoss::ProtectionInaccessible)
                    .with_human_detail(error.to_string())
            }
            error => Diagnostic::from(error),
        }
    }
}

impl WatchPlan {
    /// The attempt a workflow run must be on from the first read, when the
    /// target URL names one.
    pub(crate) const fn expected_attempt(&self) -> Option<u64> {
        match &self.0.target {
            Target::Run(run) => run.attempt,
            Target::PullRequest(_) => None,
        }
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
