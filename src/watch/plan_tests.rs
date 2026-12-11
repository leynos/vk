//! Tests for invocation validation.

use super::{DEFAULT_LIMIT, UsageError, WatchPlan};
use crate::cli_args::{TransportPolicy, WatchArgs};
use crate::watch::diagnostic::Diagnostic;
use crate::watch::duration::DEFAULT_TIMEOUT;
use crate::watch::reducer::HeadPolicy;
use crate::watch::target::Target;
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
fn the_head_policy_follows_the_revision_flags(#[case] args: WatchArgs, #[case] policy: HeadPolicy) {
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
        vec!["pull".to_owned(), "actions/runs".to_owned()],
        "accepted resources must be enumerated"
    );
}

/// A workflow run URL used by the tests.
const RUN_URL: &str = "https://github.com/leynos/vk/actions/runs/42";

/// Arguments naming a workflow run and nothing else.
fn run_args(target: &str) -> WatchArgs {
    WatchArgs {
        target: target.to_owned(),
        ..WatchArgs::default()
    }
}

#[rstest]
#[case::current_attempt(RUN_URL, None)]
#[case::named_attempt("https://github.com/leynos/vk/actions/runs/42/attempts/2", Some(2))]
fn a_run_target_pins_the_attempt_its_url_names(#[case] url: &str, #[case] attempt: Option<u64>) {
    let plan = WatchPlan::from_args(&run_args(url), false).expect("a run URL is accepted");
    assert!(
        matches!(plan.target, Target::Run(_)),
        "the target is a workflow run: {:?}",
        plan.target
    );
    assert_eq!(
        plan.expected_attempt(),
        attempt,
        "only an attempt named in the URL is required from the first read"
    );
}

#[test]
fn a_pull_request_expects_no_attempt() {
    let plan = WatchPlan::from_args(&valid_args(), false).expect("valid arguments");
    assert_eq!(
        plan.expected_attempt(),
        None,
        "attempts belong to workflow runs"
    );
}

#[rstest]
#[case::required(WatchArgs { required: true, ..run_args(RUN_URL) }, "--required")]
#[case::expect_head(
    WatchArgs { expect_head: Some(SHA.to_owned()), ..run_args(RUN_URL) },
    "--expect-head"
)]
#[case::follow_head(WatchArgs { follow_head: true, ..run_args(RUN_URL) }, "--follow-head")]
fn pull_request_options_are_refused_for_a_run(#[case] args: WatchArgs, #[case] flag: &str) {
    let error = WatchPlan::from_args(&args, false).expect_err("the option does not apply");
    assert_eq!(
        (error.code(), error.to_string()),
        (
            "pull_request_only_option",
            format!("{flag} applies only to pull request targets")
        ),
        "the rejection names the option"
    );
}
