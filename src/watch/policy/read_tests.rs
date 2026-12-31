//! Tests for reading a branch's required checks.

use rstest::rstest;
use serde_json::{Value, json};

use super::{Branch, Requirement, branch_path, read};
use crate::watch::api::{ApiClient, ApiOrigin, RequestCounts, Secret};
use crate::watch::budget::fake::OpenBudget;
use crate::watch::budget::{Deferral, DeferralReason};
use crate::watch::clock::fake::FakeClock;
use crate::watch::http::HttpError;
use crate::watch::http::fake::FakeHttp;
use crate::watch::reducer::{FetchFailure, PolicyLoss};
use crate::watch::target::PullRequestTarget;

/// What GitHub says when classic protection is absent.
fn not_protected() -> Value {
    json!({ "message": "Branch not protected" })
}

/// One ruleset rule requiring `checks`, as `(context, integration_id)`.
fn status_rule(checks: &[(&str, Option<u64>)]) -> Value {
    let checks: Vec<Value> = checks
        .iter()
        .map(|(context, app)| json!({ "context": context, "integration_id": app }))
        .collect();
    json!({
        "type": "required_status_checks",
        "ruleset_id": 4,
        "parameters": {
            "strict_required_status_checks_policy": false,
            "required_status_checks": checks
        }
    })
}

/// What one policy read produced, with the requests it made.
struct Outcome {
    /// The read's result.
    result: Result<Vec<Requirement>, FetchFailure>,
    /// URLs requested, in order.
    urls: Vec<String>,
}

/// Read the policy of `branch` against `http`.
async fn read_branch(http: &FakeHttp, branch: &str) -> Outcome {
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let api = ApiClient::new(http, &origin, &counts, &budget);
    let token = Secret::installation_token("ghs_policy".to_owned(), 99);
    let target = PullRequestTarget {
        owner: "octo".to_owned(),
        repo: "widgets".to_owned(),
        number: 7,
    };
    let result = read(
        &api,
        &token,
        Branch {
            target: &target,
            name: branch,
        },
        &FakeClock::new(),
    )
    .await;
    Outcome {
        result,
        urls: http.sent().into_iter().map(|sent| sent.url).collect(),
    }
}

/// Requirements as `(context, app)` pairs.
fn pairs(requirements: &[Requirement]) -> Vec<(&str, Option<u64>)> {
    requirements
        .iter()
        .map(|requirement| (requirement.context.as_str(), requirement.app_id))
        .collect()
}

#[tokio::test]
async fn rulesets_and_classic_protection_are_read_and_merged() {
    let http = FakeHttp::default();
    http.reply(
        200,
        &json!([
            { "type": "pull_request", "parameters": { "required_approving_review_count": 1 } },
            status_rule(&[("build", Some(15368)), ("lint", None)]),
            { "type": "deletion" }
        ]),
    );
    http.reply(
        200,
        &json!({
            "strict": true,
            "contexts": ["lint", "coverage"],
            "checks": [
                { "context": "lint", "app_id": null },
                { "context": "coverage", "app_id": -1 }
            ]
        }),
    );

    let outcome = read_branch(&http, "main").await;

    let requirements = outcome.result.expect("the policy is read");
    assert_eq!(
        pairs(&requirements),
        vec![("build", Some(15368)), ("coverage", None), ("lint", None)],
        "both mechanisms contribute, each requirement once, sorted"
    );
    assert_eq!(
        outcome.urls,
        vec![
            "https://api.github.com/repos/octo/widgets/rules/branches/main?per_page=100&page=1",
            "https://api.github.com/repos/octo/widgets/branches/main/protection/required_status_checks",
        ],
        "one request to each mechanism"
    );
}

#[rstest]
#[case::unprotected("Branch not protected")]
#[case::no_status_checks("Required status checks not enabled")]
#[tokio::test]
async fn a_branch_that_requires_nothing_yields_an_empty_policy(#[case] message: &str) {
    let http = FakeHttp::default();
    http.reply(200, &json!([{ "type": "non_fast_forward" }]));
    http.reply(404, &json!({ "message": message }));

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        outcome.result,
        Ok(Vec::new()),
        "both mechanisms were read and neither requires a check"
    );
}

#[tokio::test]
async fn classic_protection_without_bindings_falls_back_to_contexts() {
    let http = FakeHttp::default();
    http.reply(200, &json!([]));
    http.reply(200, &json!({ "strict": false, "contexts": ["build"] }));

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        pairs(&outcome.result.expect("the policy is read")),
        vec![("build", None)],
        "the older list still names the required checks"
    );
}

#[rstest]
#[case::forbidden(403, json!({ "message": "Resource not accessible by integration" }))]
#[case::hidden(404, json!({ "message": "Not Found" }))]
#[case::silent_404(404, json!({}))]
#[tokio::test]
async fn protection_that_cannot_be_read_is_never_an_empty_policy(
    #[case] status: u16,
    #[case] body: Value,
) {
    let http = FakeHttp::default();
    http.reply(200, &json!([status_rule(&[("build", None)])]));
    http.reply(status, &body);

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        outcome.result,
        Err(FetchFailure::Requirements(
            PolicyLoss::ProtectionInaccessible
        )),
        "a withheld answer may hide required checks"
    );
}

#[rstest]
#[case::forbidden(403)]
#[case::not_found(404)]
#[tokio::test]
async fn rules_that_cannot_be_read_are_a_policy_loss(#[case] status: u16) {
    let http = FakeHttp::default();
    http.reply(status, &not_protected());

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        outcome.result,
        Err(FetchFailure::Requirements(PolicyLoss::RulesInaccessible)),
        "even the wording of an unprotected branch does not excuse the rules endpoint"
    );
    assert_eq!(
        outcome.urls.len(),
        1,
        "nothing more is asked: {:?}",
        outcome.urls
    );
}

#[tokio::test]
async fn a_rule_requiring_workflows_is_not_supported() {
    let http = FakeHttp::default();
    http.reply(
        200,
        &json!([
            status_rule(&[("build", None)]),
            { "type": "workflows", "parameters": { "workflows": [{ "path": ".github/workflows/ci.yml" }] } }
        ]),
    );

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        outcome.result,
        Err(FetchFailure::Requirements(PolicyLoss::UnsupportedRule)),
        "a requirement that cannot be mapped to check names is not dropped"
    );
}

#[tokio::test]
async fn rules_are_read_across_pages() {
    let http = FakeHttp::default();
    let filler: Vec<Value> = (0..100).map(|_| json!({ "type": "deletion" })).collect();
    http.reply(200, &Value::Array(filler));
    http.reply(200, &json!([status_rule(&[("late", None)])]));
    http.reply(404, &not_protected());

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        pairs(&outcome.result.expect("the policy is read")),
        vec![("late", None)],
        "a requirement on the second page is found"
    );
    assert!(
        outcome
            .urls
            .get(1)
            .is_some_and(|url| url.ends_with("page=2")),
        "the second page is asked for: {:?}",
        outcome.urls
    );
}

#[tokio::test]
async fn more_rules_than_are_read_is_a_policy_loss() {
    let http = FakeHttp::default();
    let full: Vec<Value> = (0..100).map(|_| json!({ "type": "deletion" })).collect();
    for _ in 0..10 {
        http.reply(200, &Value::Array(full.clone()));
    }

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        outcome.result,
        Err(FetchFailure::Requirements(PolicyLoss::TooManyRules)),
        "an unread page may hold a requirement"
    );
    assert_eq!(outcome.urls.len(), 10, "reading is bounded");
}

#[rstest]
#[case::server_error(500, FetchFailure::Transient)]
#[case::unauthorized(401, FetchFailure::AccessDenied)]
#[case::odd(418, FetchFailure::Protocol)]
#[tokio::test]
async fn other_refusals_keep_their_meaning(#[case] status: u16, #[case] expected: FetchFailure) {
    let http = FakeHttp::default();
    http.reply(200, &json!([]));
    http.reply(status, &json!({ "message": "no" }));

    let outcome = read_branch(&http, "main").await;

    assert_eq!(outcome.result, Err(expected), "status {status}");
}

#[tokio::test]
async fn a_rate_limit_or_a_lost_connection_is_tried_again_later() {
    let limited = FakeHttp::default();
    limited.reply_with(
        403,
        &[("retry-after", "30")],
        &json!({ "message": "slow down" }),
    );
    let dropped = FakeHttp::default();
    dropped.fail(HttpError::Transport);

    for (http, expected) in [
        (
            &limited,
            FetchFailure::Deferred(Deferral {
                reason: DeferralReason::Cooldown,
                until: Some(
                    chrono::DateTime::<chrono::Utc>::UNIX_EPOCH
                        + std::time::Duration::from_secs(30),
                ),
            }),
        ),
        (&dropped, FetchFailure::Transient),
    ] {
        let outcome = read_branch(http, "main").await;
        assert_eq!(
            outcome.result,
            Err(expected),
            "a refusal for haste says nothing about the policy"
        );
    }
}

#[rstest]
#[case::no_parameters(json!({ "type": "required_status_checks" }))]
#[case::no_check_list(json!({ "type": "required_status_checks", "parameters": {} }))]
#[tokio::test]
async fn a_malformed_status_rule_is_a_protocol_failure(#[case] rule: Value) {
    let http = FakeHttp::default();
    http.reply(200, &json!([rule]));

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        outcome.result,
        Err(FetchFailure::Protocol),
        "a status rule without its checks cannot be read as requiring none"
    );
}

#[tokio::test]
async fn classic_protection_that_names_no_list_is_a_protocol_failure() {
    let http = FakeHttp::default();
    http.reply(200, &json!([]));
    http.reply(200, &json!({ "strict": true }));

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        outcome.result,
        Err(FetchFailure::Protocol),
        "a reply with neither list cannot be read as requiring nothing"
    );
}

#[rstest]
#[case::plain("main", Some("main"))]
#[case::nested("release/1.x", Some("release/1.x"))]
#[case::encoded("fix#1?x", Some("fix%231%3Fx"))]
#[case::empty("", None)]
#[case::parent("../../user", None)]
#[case::dot("a/./b", None)]
#[case::doubled("a//b", None)]
#[case::leading("/main", None)]
fn branch_names_are_encoded_and_cannot_leave_their_place(
    #[case] branch: &str,
    #[case] expected: Option<&str>,
) {
    assert_eq!(
        branch_path(branch).as_deref(),
        expected,
        "branch {branch:?}"
    );
}

#[tokio::test]
async fn a_name_that_is_not_a_branch_sends_nothing() {
    let http = FakeHttp::default();

    let outcome = read_branch(&http, "../../orgs/octo").await;

    assert_eq!(
        outcome.result,
        Err(FetchFailure::Protocol),
        "the name is refused"
    );
    assert!(
        outcome.urls.is_empty(),
        "no request carries the token: {:?}",
        outcome.urls
    );
}
