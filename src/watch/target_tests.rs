//! Tests for target URL parsing.

use rstest::rstest;

use super::{PullRequestTarget, RunTarget, Target, TargetError, parse_target};
use crate::github_app::auth::{PULL_REQUEST_PERMISSIONS, Permission, RUN_PERMISSIONS};

#[test]
fn parses_a_canonical_pull_request_url() {
    let target = parse_target("https://github.com/leynos/vk.rs/pull/123");
    assert_eq!(
        target,
        Ok(Target::PullRequest(PullRequestTarget {
            repository: crate::repo_slug::RepoSlug::new("leynos", "vk.rs")
                .expect("valid repository"),
            number: crate::identifiers::ResourceNumber::parse(123).expect("valid PR number"),
        })),
        "a canonical URL should yield its owner, repository, and number"
    );
}

#[rstest]
#[case::current_attempt("https://github.com/leynos/vk/actions/runs/9876543210", None)]
#[case::named_attempt(
    "https://github.com/leynos/vk/actions/runs/9876543210/attempts/3",
    Some(3)
)]
fn parses_a_canonical_run_url(#[case] text: &str, #[case] attempt: Option<u64>) {
    assert_eq!(
        parse_target(text),
        Ok(Target::Run(RunTarget {
            repository: crate::repo_slug::RepoSlug::new("leynos", "vk").expect("valid repository"),
            run_id: 9_876_543_210,
            attempt,
        })),
        "{text} should yield the run and the attempt it names"
    );
}

#[test]
fn a_run_url_round_trips_without_its_attempt() {
    let target = parse_target("https://github.com/leynos/vk/actions/runs/42/attempts/2")
        .expect("a run URL parses");
    assert_eq!(
        (target.url().as_str(), target.kind()),
        (
            "https://github.com/leynos/vk/actions/runs/42",
            "workflow_run"
        ),
        "the canonical URL names the run; the attempt is reported separately"
    );
}

#[rstest]
#[case::pull_request("https://github.com/leynos/vk/pull/7", PULL_REQUEST_PERMISSIONS)]
#[case::run("https://github.com/leynos/vk/actions/runs/42", RUN_PERMISSIONS)]
fn a_token_is_scoped_to_the_repository_and_what_the_target_needs(
    #[case] text: &str,
    #[case] permissions: &[Permission],
) {
    let target = parse_target(text).expect("the URL parses");
    let scope = target.token_scope();
    assert_eq!(
        (scope.owner, scope.repo, scope.permissions),
        ("leynos", "vk", permissions),
        "{text} needs exactly these read permissions"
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
#[case::repository_only("https://github.com/leynos/vk")]
#[case::run_job("https://github.com/leynos/vk/actions/runs/42/job/99")]
#[case::run_without_id("https://github.com/leynos/vk/actions/runs")]
#[case::run_trailing_slash("https://github.com/leynos/vk/actions/runs/42/")]
#[case::attempt_without_number("https://github.com/leynos/vk/actions/runs/42/attempts")]
#[case::actions_without_runs("https://github.com/leynos/vk/actions/7")]
#[case::workflow_file("https://github.com/leynos/vk/actions/workflows/ci.yml")]
fn rejects_non_canonical_urls(#[case] text: &str) {
    assert_eq!(
        parse_target(text),
        Err(TargetError::NotCanonical),
        "{text} is not a canonical target URL"
    );
}

#[rstest]
#[case::issue("https://github.com/leynos/vk/issues/7", "issues")]
#[case::commit("https://github.com/leynos/vk/commit/abc123", "commit")]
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
        error.to_string().contains("supported: pull, actions/runs"),
        "the message must enumerate accepted resources: {error}"
    );
}

#[rstest]
#[case::zero("https://github.com/leynos/vk/pull/0")]
#[case::leading_zero("https://github.com/leynos/vk/pull/007")]
#[case::word("https://github.com/leynos/vk/pull/latest")]
#[case::overflow("https://github.com/leynos/vk/pull/99999999999999999999999")]
#[case::run_word("https://github.com/leynos/vk/actions/runs/latest")]
#[case::attempt_zero("https://github.com/leynos/vk/actions/runs/42/attempts/0")]
fn rejects_invalid_numbers(#[case] text: &str) {
    assert_eq!(
        parse_target(text),
        Err(TargetError::InvalidNumber),
        "{text} carries an invalid number"
    );
}
