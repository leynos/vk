//! Tests for reading snapshots through GraphQL.

use rstest::rstest;
use serde_json::{Value, json};

use super::{GraphqlSnapshots, SnapshotSource};
use crate::watch::api::{ApiClient, ApiOrigin, RequestCounts};
use crate::watch::auth::fake::{FakeProvider, credential};
use crate::watch::budget::fake::OpenBudget;
use crate::watch::clock::fake::FakeClock;
use crate::watch::http::HttpError;
use crate::watch::http::fake::FakeHttp;
use crate::watch::reducer::FetchFailure;
use crate::watch::snapshot::IncompleteReason::{InconsistentRead, StaleRollup};
use crate::watch::snapshot::fixtures::{BASE, HEAD, OTHER, check_run, page};
use crate::watch::snapshot::{
    Base, CheckKind, CheckState, Completeness, IncompleteReason, Snapshot, Tokens,
};
use crate::watch::target::PullRequestTarget;

#[path = "fetch_tests/evidence.rs"]
mod evidence;

/// What one fetch produced, with what it cost.
struct Fetched {
    /// The fetch result.
    result: Result<Snapshot, FetchFailure>,
    /// GraphQL requests issued.
    graphql_requests: u32,
    /// GraphQL points charged.
    graphql_points: u32,
}

/// Fetch one snapshot against `http` with a long-lived token.
async fn fetch(http: &FakeHttp) -> Fetched {
    let provider = FakeProvider::issuing("ghs_renewed");
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let clock = FakeClock::new();
    let target = PullRequestTarget {
        owner: "octo".to_owned(),
        repo: "widgets".to_owned(),
        number: 7,
    };
    let held = credential("ghs_first", 3600);
    let tokens = Tokens::new(&clock, &provider, target.token_scope(), held);
    let source = GraphqlSnapshots {
        target: &target,
        api: ApiClient::new(http, &origin, &counts, &budget),
        counts: &counts,
        clock: &clock,
        tokens: &tokens,
    };
    let result = source.fetch().await;
    Fetched {
        result,
        graphql_requests: counts.graphql(),
        graphql_points: counts.graphql_points(),
    }
}

#[tokio::test]
async fn reads_checks_and_statuses_from_one_page() {
    let http = FakeHttp::default();
    let nodes = json!([
        check_run("build", "COMPLETED", Some("SUCCESS")),
        check_run("lint", "IN_PROGRESS", None),
        { "__typename": "StatusContext", "context": "coverage", "state": "FAILURE",
          "targetUrl": "https://cov.example/1" }
    ]);
    http.reply(200, &page(HEAD, HEAD, &nodes, None));

    let fetched = fetch(&http).await;
    let snapshot = fetched.result.expect("snapshot is read");

    assert_eq!(snapshot.head_sha, HEAD, "the snapshot is bound to the head");
    assert_eq!(
        snapshot.base,
        Base {
            ref_name: "main".to_owned(),
            sha: BASE.to_owned(),
        },
        "the snapshot records what the head would merge into"
    );
    assert_eq!(
        snapshot.completeness,
        Completeness::Complete,
        "one page is the whole collection"
    );
    let summary: Vec<_> = snapshot
        .checks
        .iter()
        .map(|check| (check.name.as_str(), check.kind, check.state))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("build", CheckKind::CheckRun, CheckState::Success),
            ("lint", CheckKind::CheckRun, CheckState::Pending),
            ("coverage", CheckKind::Status, CheckState::Failure),
        ],
        "each context is classified"
    );
    assert_eq!(
        snapshot
            .checks
            .first()
            .and_then(|check| check.app.as_deref()),
        Some("actions"),
        "the owning app is recorded"
    );
    assert_eq!(
        (fetched.graphql_requests, fetched.graphql_points),
        (1, 1),
        "the request and its reported cost are counted"
    );
    let sent = http.sent();
    let request = sent.first().expect("one request was sent");
    assert_eq!(
        (
            request.url.as_str(),
            request.authorization.as_str(),
            request.body.get("variables")
        ),
        (
            "https://api.github.com/graphql",
            "Bearer ghs_first",
            Some(&json!({ "owner": "octo", "name": "widgets", "number": 7, "cursor": null }))
        ),
        "the GraphQL endpoint is asked with the installation token, by verified identifiers"
    );
}

#[tokio::test]
async fn follows_pagination_so_a_late_failure_is_seen() {
    let http = FakeHttp::default();
    http.reply(
        200,
        &page(
            HEAD,
            HEAD,
            &json!([check_run("a", "COMPLETED", Some("SUCCESS"))]),
            Some("c1"),
        ),
    )
    .reply(
        200,
        &page(
            HEAD,
            HEAD,
            &json!([check_run("z", "COMPLETED", Some("FAILURE"))]),
            None,
        ),
    );

    let fetched = fetch(&http).await;
    let snapshot = fetched.result.expect("snapshot is read");

    assert_eq!(
        snapshot.checks.last().map(|check| check.state),
        Some(CheckState::Failure),
        "a failure on the second page is part of the evidence"
    );
    assert_eq!(
        snapshot.completeness,
        Completeness::Complete,
        "both pages were read"
    );
    assert_eq!(
        fetched.graphql_requests, 2,
        "each page is a counted request"
    );
    let cursors: Vec<_> = http
        .sent()
        .iter()
        .map(|request| request.body.pointer("/variables/cursor").cloned())
        .collect();
    assert_eq!(
        cursors,
        vec![Some(Value::Null), Some(json!("c1"))],
        "the second request resumes at the first page's cursor"
    );
}

#[rstest]
#[case::head_moved("/headRefOid", json!(OTHER), InconsistentRead)]
#[case::base_retargeted("/baseRefName", json!("release"), InconsistentRead)]
#[case::base_moved("/baseRefOid", json!(OTHER), InconsistentRead)]
#[case::rollup_for_an_older_commit("/commits/nodes/0/commit/oid", json!(OTHER), StaleRollup)]
#[case::unreadable_suites(
    "/commits/nodes/0/commit/checkSuites",
    Value::Null,
    IncompleteReason::CollectionLimit
)]
#[case::rollup_gone(
    "/commits/nodes/0/commit/statusCheckRollup",
    Value::Null,
    InconsistentRead
)]
#[tokio::test]
async fn a_read_that_spans_revisions_is_incomplete(
    #[case] field: &str,
    #[case] second_value: Value,
    #[case] reason: IncompleteReason,
) {
    let http = FakeHttp::default();
    let success = || json!([check_run("a", "COMPLETED", Some("SUCCESS"))]);
    let mut second = page(HEAD, HEAD, &success(), None);
    let pointer = format!("/data/repository/pullRequest{field}");
    *second.pointer_mut(&pointer).expect("fixture has the field") = second_value;
    http.reply(200, &page(HEAD, HEAD, &success(), Some("c1")))
        .reply(200, &second);

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert_eq!(
        snapshot.completeness,
        Completeness::Incomplete(reason),
        "evidence from two revisions or two bases must not be presented as complete"
    );
}

/// Cursors `c1` to `c<count>`, each naming a different further page.
fn distinct_cursors(count: usize) -> Vec<String> {
    (1..=count).map(|index| format!("c{index}")).collect()
}

#[rstest]
#[case::full_pages(100, distinct_cursors(12), 10, IncompleteReason::CollectionLimit)]
#[case::empty_pages_never_end(0, distinct_cursors(12), 10, IncompleteReason::CollectionLimit)]
#[case::cursor_repeats(0, vec!["c1".to_owned(); 3], 2, IncompleteReason::InconsistentRead)]
#[tokio::test]
async fn pagination_is_bounded_by_pages_and_says_why_it_stopped(
    #[case] per_page: usize,
    #[case] cursors: Vec<String>,
    #[case] requests: u32,
    #[case] reason: IncompleteReason,
) {
    let http = FakeHttp::default();
    let nodes: Vec<Value> = (0..per_page)
        .map(|index| check_run(&format!("c{index}"), "COMPLETED", Some("SUCCESS")))
        .collect();
    for cursor in &cursors {
        http.reply(200, &page(HEAD, HEAD, &json!(nodes), Some(cursor)));
    }

    let fetched = fetch(&http).await;
    let snapshot = fetched.result.expect("snapshot is read");

    assert_eq!(
        (
            snapshot.completeness,
            fetched.graphql_requests,
            snapshot.checks.len() <= 1000
        ),
        (Completeness::Incomplete(reason), requests, true),
        "a read that cannot finish is incomplete, and nothing is read past the bounds"
    );
}

#[tokio::test]
async fn a_commit_without_a_rollup_has_no_checks() {
    let http = FakeHttp::default();
    let mut body = page(HEAD, HEAD, &json!([]), None);
    *body
        .pointer_mut("/data/repository/pullRequest/commits/nodes/0/commit/statusCheckRollup")
        .expect("fixture has a rollup") = Value::Null;
    http.reply(200, &body);

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert!(snapshot.checks.is_empty(), "no rollup means no checks yet");
    assert_eq!(
        snapshot.completeness,
        Completeness::Complete,
        "the read itself is complete"
    );
}

/// A page that says another follows but gives no cursor to ask for it by.
fn page_without_a_cursor() -> Value {
    let mut body = page(HEAD, HEAD, &json!([]), Some("c1"));
    let cursor = "/data/repository/pullRequest/commits/nodes/0/commit/statusCheckRollup/contexts/pageInfo/endCursor";
    if let Some(value) = body.pointer_mut(cursor) {
        *value = Value::Null;
    }
    body
}

#[rstest]
#[case::rate_limited(json!({ "errors": [{ "type": "RATE_LIMITED" }] }), FetchFailure::Transient)]
#[case::not_found(
    json!({ "data": { "repository": null }, "errors": [{ "type": "NOT_FOUND" }] }),
    FetchFailure::AccessDenied
)]
#[case::forbidden(json!({ "errors": [{ "type": "FORBIDDEN" }] }), FetchFailure::AccessDenied)]
#[case::partial_data(
    json!({ "data": { "repository": null }, "errors": [{ "message": "timeout" }] }),
    FetchFailure::Protocol
)]
#[case::missing_pull_request(
    json!({ "data": { "repository": { "pullRequest": null } } }),
    FetchFailure::AccessDenied
)]
// A private repository hides the head commit from a token without Contents.
#[case::hidden_commit(
    json!({ "data": { "repository": { "pullRequest": {
        "state": "OPEN", "headRefOid": HEAD, "baseRefName": "main", "baseRefOid": HEAD,
        "commits": { "nodes": [null] }
    } } } }),
    FetchFailure::AccessDenied
)]
#[case::further_page_without_a_cursor(page_without_a_cursor(), FetchFailure::Protocol)]
#[case::no_data(json!({}), FetchFailure::Protocol)]
#[case::wrong_shape(json!({ "data": { "repository": { "pullRequest": 5 } } }), FetchFailure::Protocol)]
#[tokio::test]
async fn classifies_graphql_failures(#[case] body: Value, #[case] expected: FetchFailure) {
    let http = FakeHttp::default();
    http.reply(200, &body);
    assert_eq!(
        fetch(&http).await.result,
        Err(expected),
        "unexpected classification of {body}"
    );
}

/// An HTTP answer with `status` and `headers`.
const fn reply(status: u16, headers: Headers) -> (u16, Headers) {
    (status, headers)
}

/// Response headers as name and value pairs.
type Headers = &'static [(&'static str, &'static str)];

#[rstest]
#[case::bad_gateway(Ok(reply(502, &[])), FetchFailure::Transient)]
#[case::secondary_limit(Ok(reply(403, &[("retry-after", "60")])), FetchFailure::Transient)]
#[case::primary_limit(Ok(reply(403, &[("x-ratelimit-remaining", "0")])), FetchFailure::Transient)]
#[case::too_many_requests(Ok(reply(429, &[("retry-after", "5")])), FetchFailure::Transient)]
#[case::bare_too_many_requests(Ok(reply(429, &[])), FetchFailure::Transient)]
#[case::unauthorized(Ok(reply(401, &[])), FetchFailure::AccessDenied)]
#[case::forbidden(Ok(reply(403, &[])), FetchFailure::AccessDenied)]
#[case::teapot(Ok(reply(418, &[])), FetchFailure::Protocol)]
#[case::timeout(Err(HttpError::Timeout), FetchFailure::Transient)]
#[case::transport(Err(HttpError::Transport), FetchFailure::Transient)]
#[case::oversized(Err(HttpError::BodyTooLarge), FetchFailure::Protocol)]
#[tokio::test]
async fn classifies_http_and_transport_failures(
    #[case] answer: Result<(u16, Headers), HttpError>,
    #[case] expected: FetchFailure,
) {
    let http = FakeHttp::default();
    match answer {
        Ok((status, headers)) => http.reply_with(status, headers, &json!({ "message": "no" })),
        Err(failure) => http.fail(failure),
    };
    assert_eq!(
        fetch(&http).await.result,
        Err(expected),
        "unexpected classification of {answer:?}"
    );
}

#[rstest]
#[case::absent(false)]
#[case::null(true)]
#[tokio::test]
async fn unreadable_suites_cannot_verify_passing_checks(#[case] is_null: bool) {
    let http = FakeHttp::default();
    let checks = json!([check_run("build", "COMPLETED", Some("SUCCESS"))]);
    let candidate = page(HEAD, HEAD, &checks, None);
    let mut verification = candidate.clone();
    let commit = verification
        .pointer_mut("/data/repository/pullRequest/commits/nodes/0/commit")
        .and_then(Value::as_object_mut)
        .expect("fixture carries the commit");
    assert!(
        commit.remove("checkSuites").is_some(),
        "start with known suites"
    );
    if is_null {
        commit.insert("checkSuites".to_owned(), Value::Null);
    }
    http.reply(200, &candidate).reply(200, &verification);
    let first = fetch(&http).await.result.expect("read the candidate");
    assert_eq!(
        first.completeness,
        Completeness::Complete,
        "candidate has complete evidence"
    );
    let next = fetch(&http).await.result.expect("read verification");
    assert_eq!(
        next.completeness,
        Completeness::Incomplete(IncompleteReason::CollectionLimit),
        "missing first-page suites must invalidate the verification"
    );
}
