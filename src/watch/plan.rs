//! Validate merged arguments into an executable watch plan.
//!
//! Validation runs before any credential is acquired, so an invalid
//! invocation costs no network request and can never leak a token into a
//! diagnostic.

use std::time::Duration;

use thiserror::Error;

use super::diagnostic::Diagnostic;
use super::outcome::requirements_unavailable;
use super::reducer::{HeadPolicy, PolicyLoss};
use super::target::{SUPPORTED_RESOURCES, Target, TargetError, parse_target};
use crate::cli_args::watch::ColorPolicy;
use crate::cli_args::{TransportPolicy, WatchArgs};
use crate::cli_common::duration::{DEFAULT_TIMEOUT, DurationError, parse_timeout};
use crate::github_app::auth::{AuthError, REQUIRED_CHECKS_PERMISSIONS, TokenScope};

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
    ///
    /// For example, a 40-character upper-case SHA becomes lower-case, while
    /// a short SHA is rejected.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let is_full_sha = text.len() == FULL_SHA_LENGTH
            && text.chars().all(|character| character.is_ascii_hexdigit());
        is_full_sha.then(|| Self(text.to_ascii_lowercase()))
    }

    /// Borrow the validated SHA for protocols and display.
    ///
    /// For example, a parsed SHA remains a 40-character hexadecimal string.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for CommitSha {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl std::fmt::Display for CommitSha {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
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
pub(crate) struct WatchPlan {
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

/// The first option given that only makes sense for a pull request.
///
/// A workflow run is one execution of one commit: it has no required-check
/// set to select and no head that can move.
fn pull_request_only_flag(args: &WatchArgs) -> Option<&'static str> {
    [
        ("--required", args.required),
        ("--expect-head", args.expect_head.is_some()),
        ("--follow-head", args.follow_head),
    ]
    .into_iter()
    .find_map(|(flag, is_given)| is_given.then_some(flag))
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
        match &self.target {
            Target::Run(run) => run.attempt,
            Target::PullRequest(_) => None,
        }
    }

    /// Validate merged arguments.
    ///
    /// # Errors
    ///
    /// Returns a [`UsageError`] naming the first invalid input.
    pub(crate) fn from_args(
        args: &WatchArgs,
        has_cli_personal_token: bool,
    ) -> Result<Self, UsageError> {
        if has_cli_personal_token {
            return Err(UsageError::PersonalTokenConflict);
        }
        let target = parse_target(&args.target)?;
        if let (Target::Run(_), Some(flag)) = (&target, pull_request_only_flag(args)) {
            return Err(UsageError::PullRequestOnly { flag });
        }
        let expected_head = args
            .expect_head
            .as_deref()
            .map(|sha| CommitSha::parse(sha).ok_or(UsageError::InvalidExpectHead))
            .transpose()?;
        let head_policy = match (args.follow_head, expected_head) {
            (true, Some(_)) => return Err(UsageError::HeadPolicyConflict),
            (true, None) => HeadPolicy::Follow,
            (false, expected) => HeadPolicy::Pin(expected),
        };
        if args.stream && !args.json {
            return Err(UsageError::StreamWithoutJson);
        }
        let timeout = args
            .timeout
            .as_deref()
            .map_or(Ok(DEFAULT_TIMEOUT), parse_timeout)?;
        let limit = args.limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(UsageError::InvalidLimit);
        }
        Ok(Self {
            target,
            head_policy,
            is_required_selection: args.required,
            transport: args.transport.unwrap_or(TransportPolicy::Auto),
            timeout,
            limit,
            is_stream: args.stream,
            color: args.color.unwrap_or(ColorPolicy::Auto),
            is_plain: args.plain,
        })
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
