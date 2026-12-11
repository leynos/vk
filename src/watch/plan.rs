//! Validate merged arguments into an executable watch plan.
//!
//! Validation runs before any credential is acquired, so an invalid
//! invocation costs no network request and can never leak a token into a
//! diagnostic.

use std::time::Duration;

use thiserror::Error;

use super::diagnostic::Diagnostic;
use super::duration::{DEFAULT_TIMEOUT, DurationError, parse_timeout};
use super::reducer::HeadPolicy;
use super::target::{PullRequestTarget, SUPPORTED_RESOURCES, TargetError, parse_target};
use crate::cli_args::watch::ColorPolicy;
use crate::cli_args::{TransportPolicy, WatchArgs};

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
pub(crate) struct WatchPlan {
    /// Pull request to observe.
    pub(crate) target: PullRequestTarget,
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
        let expected_head = args
            .expect_head
            .as_deref()
            .map(|sha| CommitSha::parse(sha).ok_or(UsageError::InvalidExpectHead))
            .transpose()?;
        let head_policy = match (args.follow_head, expected_head) {
            (true, Some(_)) => return Err(UsageError::HeadPolicyConflict),
            (true, None) => HeadPolicy::Follow,
            (false, expected) => HeadPolicy::Pin(expected.map(CommitSha::into_inner)),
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
mod tests {
    //! Tests for invocation validation.

    use super::{DEFAULT_LIMIT, UsageError, WatchPlan};
    use crate::cli_args::{TransportPolicy, WatchArgs};
    use crate::watch::diagnostic::Diagnostic;
    use crate::watch::duration::DEFAULT_TIMEOUT;
    use crate::watch::reducer::HeadPolicy;
    use rstest::rstest;

    /// A full SHA used by the tests.
    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    /// Arguments naming a valid pull request and nothing else.
    fn valid_args() -> WatchArgs {
        WatchArgs {
            target: "https://github.com/leynos/vk/pull/7".to_owned(),
            ..WatchArgs::default()
        }
    }

    #[test]
    fn applies_documented_defaults() {
        let plan = WatchPlan::from_args(&valid_args(), false).expect("valid arguments");
        assert_eq!(plan.timeout, DEFAULT_TIMEOUT, "default deadline is 45m");
        assert_eq!(plan.limit, DEFAULT_LIMIT, "default display limit is 50");
        assert_eq!(
            plan.transport,
            TransportPolicy::Auto,
            "default transport is auto"
        );
        assert_eq!(
            plan.head_policy,
            HeadPolicy::Pin(None),
            "the first head read is pinned by default"
        );
        assert!(
            !plan.is_required_selection,
            "all observed checks are selected by default"
        );
    }

    #[test]
    fn normalizes_the_expected_head() {
        let args = WatchArgs {
            expect_head: Some(SHA.to_ascii_uppercase()),
            ..valid_args()
        };
        let plan = WatchPlan::from_args(&args, false).expect("valid arguments");
        assert_eq!(
            plan.head_policy,
            HeadPolicy::Pin(Some(SHA.to_owned())),
            "the expected head is compared in lower case"
        );
    }

    #[rstest]
    #[case::token(valid_args(), true, "personal_token_conflict")]
    #[case::target(WatchArgs { target: "nope".to_owned(), ..valid_args() }, false, "invalid_target")]
    #[case::resource(
        WatchArgs { target: "https://github.com/leynos/vk/issues/7".to_owned(), ..valid_args() },
        false,
        "unsupported_resource"
    )]
    #[case::short_sha(
        WatchArgs { expect_head: Some("0123abc".to_owned()), ..valid_args() },
        false,
        "invalid_expect_head"
    )]
    #[case::non_hex_sha(
        WatchArgs { expect_head: Some("z".repeat(40)), ..valid_args() },
        false,
        "invalid_expect_head"
    )]
    #[case::both_head_policies(
        WatchArgs { expect_head: Some(SHA.to_owned()), follow_head: true, ..valid_args() },
        false,
        "argument_conflict"
    )]
    #[case::stream_alone(
        WatchArgs { stream: true, ..valid_args() },
        false,
        "stream_requires_json"
    )]
    #[case::timeout(
        WatchArgs { timeout: Some("0s".to_owned()), ..valid_args() },
        false,
        "invalid_timeout"
    )]
    #[case::limit_zero(WatchArgs { limit: Some(0), ..valid_args() }, false, "invalid_limit")]
    #[case::limit_high(WatchArgs { limit: Some(201), ..valid_args() }, false, "invalid_limit")]
    fn rejects_invalid_invocations(
        #[case] args: WatchArgs,
        #[case] has_token: bool,
        #[case] code: &str,
    ) {
        let error = WatchPlan::from_args(&args, has_token).expect_err("invocation is invalid");
        assert_eq!(error.code(), code, "unexpected rejection: {error}");
    }

    #[rstest]
    #[case::default(valid_args(), HeadPolicy::Pin(None))]
    #[case::expected(
        WatchArgs { expect_head: Some(SHA.to_owned()), ..valid_args() },
        HeadPolicy::Pin(Some(SHA.to_owned()))
    )]
    #[case::follow(WatchArgs { follow_head: true, ..valid_args() }, HeadPolicy::Follow)]
    fn the_head_policy_follows_the_revision_flags(
        #[case] args: WatchArgs,
        #[case] policy: HeadPolicy,
    ) {
        let plan = WatchPlan::from_args(&args, false).expect("valid arguments");
        assert_eq!(plan.head_policy, policy, "unexpected head policy");
    }

    #[test]
    fn a_personal_token_is_rejected_before_the_target_is_parsed() {
        let args = WatchArgs {
            target: "nope".to_owned(),
            ..valid_args()
        };
        assert_eq!(
            WatchPlan::from_args(&args, true),
            Err(UsageError::PersonalTokenConflict),
            "the credential conflict must be reported first"
        );
    }

    #[test]
    fn unsupported_resource_diagnostic_enumerates_choices() {
        let args = WatchArgs {
            target: "https://github.com/leynos/vk/issues/7".to_owned(),
            ..valid_args()
        };
        let error = WatchPlan::from_args(&args, false).expect_err("issues are unsupported");
        let diagnostic = Diagnostic::from(error);
        assert_eq!(
            diagnostic.accepted,
            vec!["pull".to_owned()],
            "accepted resources must be enumerated"
        );
    }
}
