//! Tests for what a read keeps as evidence: GitHub's markings, contexts it
//! cannot read, runs a rerun replaced, and a test merge commit's statuses.

use rstest::rstest;
use serde_json::{Value, json};

use super::fetch;
use crate::watch::http::fake::FakeHttp;
use crate::watch::snapshot::fixtures::{HEAD, check_run, page};
use crate::watch::snapshot::{CheckKind, CheckState, Completeness, IncompleteReason};

/// A check run with identifier `id`, named `name`, in the check suite `suite`.
fn run_in_suite(id: u64, suite: u64, name: &str, conclusion: Option<&str>) -> Value {
    let status = if conclusion.is_some() {
        "COMPLETED"
    } else {
        "IN_PROGRESS"
    };
    json!({
        "__typename": "CheckRun", "databaseId": id, "name": name, "status": status,
        "conclusion": conclusion, "detailsUrl": null,
        "checkSuite": { "databaseId": suite, "app": { "slug": "actions" } }
    })
}

#[rstest]
#[case::unreadable(Value::Null)]
#[case::new_kind(json!({ "__typename": "DeploymentGate", "name": "prod" }))]
#[tokio::test]
async fn a_context_that_cannot_be_read_is_unknown(#[case] node: Value) {
    let http = FakeHttp::default();
    http.reply(200, &page(HEAD, HEAD, &json!([node]), None));

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert_eq!(
        snapshot
            .checks()
            .first()
            .map(|check| (check.kind, check.state)),
        Some((CheckKind::Unreadable, CheckState::Unknown)),
        "an unreadable context must block a passing verdict, not vanish"
    );
}

#[rstest]
#[case::rerun_under_way(
    vec![run_in_suite(7, 3, "build", Some("SUCCESS")), run_in_suite(9, 3, "build", None)],
    vec![CheckState::Pending]
)]
#[case::newer_listed_first(
    vec![run_in_suite(9, 3, "build", Some("FAILURE")), run_in_suite(7, 3, "build", Some("SUCCESS"))],
    vec![CheckState::Failure]
)]
#[case::two_suites(
    vec![run_in_suite(7, 3, "build", Some("SUCCESS")), run_in_suite(9, 4, "build", Some("FAILURE"))],
    vec![CheckState::Success, CheckState::Failure]
)]
#[tokio::test]
async fn only_the_newest_run_of_a_check_in_its_suite_is_evidence(
    #[case] nodes: Vec<Value>,
    #[case] expected: Vec<CheckState>,
) {
    let http = FakeHttp::default();
    http.reply(200, &page(HEAD, HEAD, &json!(nodes), None));

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    let states = snapshot.checks().iter().map(|check| check.state);
    assert_eq!(
        states.collect::<Vec<_>>(),
        expected,
        "a run its rerun replaced must not stand in for the newer run"
    );
}

#[rstest]
#[case::no_merge_commit(Value::Null, Completeness::Complete)]
#[case::merge_commit_without_statuses(json!({ "statusCheckRollup": null }), Completeness::Complete)]
#[case::merge_commit_with_statuses(
    json!({ "statusCheckRollup": { "state": "SUCCESS" } }),
    Completeness::Incomplete(IncompleteReason::MergeCommitStatuses)
)]
#[tokio::test]
async fn a_test_merge_commit_with_statuses_of_its_own_is_not_judged_by_the_head(
    #[case] merge_commit: Value,
    #[case] expected: Completeness,
) {
    let http = FakeHttp::default();
    let nodes = json!([check_run("build", "COMPLETED", Some("SUCCESS"))]);
    let mut body = page(HEAD, HEAD, &nodes, None);
    body.pointer_mut("/data/repository/pullRequest")
        .and_then(Value::as_object_mut)
        .expect("fixture has a pull request")
        .insert("potentialMergeCommit".to_owned(), merge_commit);
    http.reply(200, &body);

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert_eq!(
        snapshot.completeness, expected,
        "GitHub requires the test merge commit's own statuses, which the head's cannot answer for"
    );
}

#[tokio::test]
async fn githubs_required_marking_is_kept_and_its_absence_is_not_a_no() {
    let http = FakeHttp::default();
    let required = json!({
        "__typename": "CheckRun", "name": "build", "status": "COMPLETED",
        "conclusion": "SUCCESS", "isRequired": true, "detailsUrl": null, "checkSuite": null
    });
    let optional = json!({
        "__typename": "StatusContext", "context": "preview", "state": "FAILURE",
        "isRequired": false, "targetUrl": null
    });
    let unmarked = check_run("lint", "COMPLETED", Some("SUCCESS"));
    let nodes = json!([required, optional, unmarked]);
    http.reply(200, &page(HEAD, HEAD, &nodes, None));

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    let markings = snapshot.checks().iter().map(|check| check.is_required);
    assert_eq!(
        markings.collect::<Vec<_>>(),
        [Some(true), Some(false), None],
        "a marking is carried as given, and a missing one stays unknown"
    );
}

/// A page whose head commit lists `suites` of `total` as its check suites.
fn page_with_suites(
    nodes: &Value,
    suites: &[(u64, u64, &str)],
    total: usize,
    next: Option<&str>,
) -> Value {
    let suites: Vec<Value> = suites
        .iter()
        .map(|(id, workflow, created_at)| {
            json!({
                "databaseId": id, "createdAt": created_at,
                "workflowRun": { "workflow": { "databaseId": workflow } }
            })
        })
        .collect();
    let mut body = page(HEAD, HEAD, nodes, next);
    body.pointer_mut("/data/repository/pullRequest/commits/nodes/0/commit")
        .and_then(Value::as_object_mut)
        .expect("fixture has a head commit")
        .insert(
            "checkSuites".to_owned(),
            json!({ "totalCount": total, "nodes": suites }),
        );
    body
}

#[rstest]
#[case::newer_suite_has_not_reported(
    &[(3, 50, "2026-12-13T10:00:00Z"), (4, 50, "2026-12-13T11:00:00Z")],
    vec![]
)]
#[case::older_suite_listed_last(
    &[(4, 50, "2026-12-13T11:00:00Z"), (3, 50, "2026-12-13T10:00:00Z")],
    vec![]
)]
#[case::suites_of_two_workflows(
    &[(3, 50, "2026-12-13T10:00:00Z"), (4, 51, "2026-12-13T11:00:00Z")],
    vec![CheckState::Success]
)]
#[case::only_suite(&[(3, 50, "2026-12-13T10:00:00Z")], vec![CheckState::Success])]
#[tokio::test]
async fn only_the_latest_suite_of_a_workflow_is_evidence(
    #[case] suites: &[(u64, u64, &str)],
    #[case] expected: Vec<CheckState>,
) {
    let http = FakeHttp::default();
    let nodes = json!([run_in_suite(7, 3, "build", Some("SUCCESS"))]);
    http.reply(200, &page_with_suites(&nodes, suites, suites.len(), None));

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    let states = snapshot.checks().iter().map(|check| check.state);
    assert_eq!(
        (states.collect::<Vec<_>>(), snapshot.completeness),
        (expected, Completeness::Complete),
        "GitHub judges a workflow's latest suite, so an older suite's run answers nothing"
    );
}

#[tokio::test]
async fn a_suite_list_beyond_its_bound_is_incomplete() {
    let http = FakeHttp::default();
    let nodes = json!([run_in_suite(7, 3, "build", Some("SUCCESS"))]);
    let suites = [(3, 50, "2026-12-13T10:00:00Z")];
    http.reply(200, &page_with_suites(&nodes, &suites, 101, None));

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert_eq!(
        snapshot.completeness,
        Completeness::Incomplete(IncompleteReason::CollectionLimit),
        "an unseen suite could be the latest of a workflow"
    );
}

#[tokio::test]
async fn a_run_without_an_identifier_in_a_superseded_suite_is_not_evidence() {
    let http = FakeHttp::default();
    let mut run = run_in_suite(7, 3, "build", Some("SUCCESS"));
    run.as_object_mut()
        .expect("fixture is an object")
        .insert("databaseId".to_owned(), Value::Null);
    let suites = [
        (3, 50, "2026-12-13T10:00:00Z"),
        (4, 50, "2026-12-13T11:00:00Z"),
    ];
    http.reply(
        200,
        &page_with_suites(&json!([run]), &suites, suites.len(), None),
    );

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert!(
        snapshot.checks().is_empty(),
        "an older suite's success answers nothing, whether or not its run is numbered: {:?}",
        snapshot.checks()
    );
}

/// A newer workflow suite that only the second page lists, and how the read
/// ends. `second_suites` is what page 2 alone says the head commit's suites
/// are; the control case leaves suite 4 out of it to show that `build` survives
/// when nothing supersedes it.
#[rstest]
#[case::listed_in_full(
    &[(3, 50, "2026-12-13T10:00:00Z"), (4, 50, "2026-12-13T11:00:00Z")],
    2,
    Completeness::Complete,
    Some(vec!["lint"])
)]
#[case::list_truncated(
    &[(3, 50, "2026-12-13T10:00:00Z"), (4, 50, "2026-12-13T11:00:00Z")],
    101,
    Completeness::Incomplete(IncompleteReason::CollectionLimit),
    None
)]
#[case::newer_suite_absent_from_both_pages(
    &[(3, 50, "2026-12-13T10:00:00Z")],
    1,
    Completeness::Complete,
    Some(vec!["build", "lint"])
)]
#[tokio::test]
async fn a_newer_suite_seen_only_on_a_later_page_supersedes_earlier_evidence(
    #[case] second_suites: &[(u64, u64, &str)],
    #[case] second_total: usize,
    #[case] completeness: Completeness,
    #[case] names: Option<Vec<&str>>,
) {
    let http = FakeHttp::default();
    let older = [(3, 50, "2026-12-13T10:00:00Z")];
    let first = json!([run_in_suite(7, 3, "build", Some("SUCCESS"))]);
    let second = json!([run_in_suite(8, 4, "lint", Some("SUCCESS"))]);
    http.reply(200, &page_with_suites(&first, &older, 1, Some("c1")))
        .reply(
            200,
            &page_with_suites(&second, second_suites, second_total, None),
        );

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    // An incomplete read is never a verdict, so only a complete one's checks matter.
    let read: Vec<&str> = snapshot
        .checks()
        .iter()
        .map(|check| check.name.as_str())
        .collect();
    assert_eq!(
        (names.as_ref().map(|_| read.clone()), snapshot.completeness),
        (names.clone(), completeness),
        "suite 4 supersedes suite 3 only when a page lists it"
    );
}

#[tokio::test]
async fn an_unreadable_suite_makes_the_read_incomplete() {
    let http = FakeHttp::default();
    let suites = [(3, 50, "2026-12-13T10:00:00Z")];
    let mut body = page_with_suites(
        &json!([run_in_suite(7, 3, "build", Some("SUCCESS"))]),
        &suites,
        2,
        None,
    );
    body.pointer_mut("/data/repository/pullRequest/commits/nodes/0/commit/checkSuites/nodes")
        .and_then(Value::as_array_mut)
        .expect("fixture lists suites")
        .push(Value::Null);
    http.reply(200, &body);

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert_eq!(
        snapshot.completeness,
        Completeness::Incomplete(IncompleteReason::CollectionLimit),
        "an unreadable suite could be the newest of its workflow"
    );
}
