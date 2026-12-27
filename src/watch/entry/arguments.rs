//! Translate merged command options into watch policy before authentication.
use crate::cli_args::watch::ColorPolicy as Color;
use crate::cli_args::{TransportPolicy as Transport, WatchArgs};
use crate::cli_common::duration::{DEFAULT_TIMEOUT, parse_timeout};
use crate::watch::plan::{
    ColorPolicy, CommitSha, DEFAULT_LIMIT, PlanError, PlanInputs, TransportPolicy, UsageError,
    WatchPlan,
};
use crate::watch::reducer::HeadPolicy;
use crate::watch::target::{Target, parse_target};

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

/// Resolve revision flags after rejecting pull-request options on run targets.
fn head_policy(args: &WatchArgs) -> Result<HeadPolicy, UsageError> {
    let expected = args
        .expect_head
        .as_deref()
        .map(|sha| CommitSha::parse(sha).ok_or(UsageError::InvalidExpectHead))
        .transpose()?;
    match (args.follow_head, expected) {
        (true, Some(_)) => Err(UsageError::HeadPolicyConflict),
        (true, None) => Ok(HeadPolicy::Follow),
        (false, expected) => Ok(HeadPolicy::Pin(expected.map(CommitSha::into_inner))),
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
        if let (Target::Run(_), Some(flag)) = (&target, pull_request_only_flag(args)) {
            return Err(UsageError::PullRequestOnly { flag });
        }
        let head_policy = head_policy(args)?;
        if args.stream && !args.json {
            return Err(UsageError::StreamWithoutJson);
        }
        let timeout = args
            .timeout
            .as_deref()
            .map_or(Ok(DEFAULT_TIMEOUT), parse_timeout)?;
        let limit = args.limit.unwrap_or(DEFAULT_LIMIT);
        Self::try_new(PlanInputs {
            target,
            head_policy,
            is_required_selection: args.required,
            transport: match args.transport.unwrap_or(Transport::Auto) {
                Transport::Auto => TransportPolicy::Auto,
                Transport::Sse => TransportPolicy::Sse,
                Transport::Poll => TransportPolicy::Poll,
            },
            timeout,
            limit,
            is_stream: args.stream,
            color: match args.color.unwrap_or(Color::Auto) {
                Color::Auto => ColorPolicy::Auto,
                Color::Always => ColorPolicy::Always,
                Color::Never => ColorPolicy::Never,
            },
            is_plain: args.plain,
        })
        .map_err(|error| match error {
            PlanError::InvalidLimit => UsageError::InvalidLimit,
            PlanError::RunPolicy => UsageError::PullRequestOnly {
                flag: pull_request_only_flag(args).unwrap_or("--follow-head"),
            },
        })
    }
}
