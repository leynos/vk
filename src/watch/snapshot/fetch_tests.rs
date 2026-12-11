//! Tests for reading snapshots through GraphQL.

use std::cell::RefCell;

use rstest::rstest;
use serde_json::{Value, json};

use super::{GraphqlSnapshots, SnapshotSource};
use crate::watch::api::{ApiClient, ApiOrigin, RequestCounts};
use crate::watch::auth::AuthError;
use crate::watch::auth::fake::{FakeProvider, credential};
use crate::watch::clock::fake::FakeClock;
use crate::watch::http::HttpError;
use crate::watch::http::fake::FakeHttp;
use crate::watch::reducer::FetchFailure;
use crate::watch::snapshot::fixtures::{BASE, HEAD, OTHER, check_run, page};
use crate::watch::snapshot::{
    Base, CheckKind, CheckState, Completeness, IncompleteReason, Snapshot,
};
use crate::watch::target::PullRequestTarget;

/// What one fetch produced, with what it cost.
struct Fetched {
    /// The fetch result.
    result: Result<Snapshot, FetchFailure>,
    /// GraphQL requests issued.
    graphql_requests: u32,
    /// GraphQL points charged.
    graphql_points: u32,
    /// Tokens requested from the provider.
    renewals: u32,
}

/// Fetch one snapshot against `http` with a token expiring at `expiry_seconds`.
async fn fetch_with(http: &FakeHttp, expiry_seconds: i64, provider: FakeProvider) -> Fetched {
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let clock = FakeClock::new();
    let target = PullRequestTarget {
        owner: "octo".to_owned(),
        repo: "widgets".to_owned(),
        number: 7,
    };
    let source = GraphqlSnapshots {
        target: &target,
        api: ApiClient::new(http, &origin, &counts),
        counts: &counts,
        clock: &clock,
        provider: &provider,
        credential: RefCell::new(credential("ghs_first", expiry_seconds)),
    };
    let result = source.fetch().await;
    Fetched {
        result,
        graphql_requests: counts.graphql(),
        graphql_points: counts.graphql_points(),
        renewals: provider.calls.get(),
    }
}

/// Fetch one snapshot with a long-lived token.
async fn fetch(http: &FakeHttp) -> Fetched {
    let provider = FakeProvider::issuing("ghs_renewed");
    fetch_with(http, 3600, provider).await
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
        .map(|check| (check.name.as_str(), check.kind, check.state.clone()))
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
        request.url, "https://api.github.com/graphql",
        "GraphQL endpoint"
    );
    assert_eq!(
        request.authorization, "Bearer ghs_first",
        "installation token is used"
    );
    assert_eq!(
        request.body.get("variables"),
        Some(&json!({ "owner": "octo", "name": "widgets", "number": 7, "cursor": null })),
        "the query is addressed by verified identifiers"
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
        snapshot.checks.last().map(|check| check.state.clone()),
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
#[case::head_moved_between_pages(OTHER, OTHER, IncompleteReason::InconsistentRead)]
#[case::rollup_for_an_older_commit(HEAD, OTHER, IncompleteReason::StaleRollup)]
#[tokio::test]
async fn a_read_that_spans_revisions_is_incomplete(
    #[case] second_head: &str,
    #[case] second_commit: &str,
    #[case] reason: IncompleteReason,
) {
    let http = FakeHttp::default();
    let success = || json!([check_run("a", "COMPLETED", Some("SUCCESS"))]);
    http.reply(200, &page(HEAD, HEAD, &success(), Some("c1")))
        .reply(200, &page(second_head, second_commit, &success(), None));

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert_eq!(
        snapshot.completeness,
        Completeness::Incomplete(reason),
        "evidence from two revisions must not be presented as complete"
    );
}

#[tokio::test]
async fn stops_at_the_collection_bound_and_says_so() {
    let http = FakeHttp::default();
    let hundred: Vec<Value> = (0..100)
        .map(|index| check_run(&format!("c{index}"), "COMPLETED", Some("SUCCESS")))
        .collect();
    for _ in 0..12 {
        http.reply(200, &page(HEAD, HEAD, &json!(hundred), Some("more")));
    }

    let fetched = fetch(&http).await;
    let snapshot = fetched.result.expect("snapshot is read");

    assert_eq!(snapshot.checks.len(), 1000, "collection stops at the bound");
    assert_eq!(
        snapshot.completeness,
        Completeness::Incomplete(IncompleteReason::CollectionLimit),
        "a truncated collection is never complete"
    );
    assert_eq!(
        fetched.graphql_requests, 10,
        "no page is requested past the bound"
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

#[rstest]
#[case::unreadable(Value::Null)]
#[case::new_kind(json!({ "__typename": "DeploymentGate", "name": "prod" }))]
#[tokio::test]
async fn a_context_that_cannot_be_read_is_unknown(#[case] node: Value) {
    let http = FakeHttp::default();
    http.reply(200, &page(HEAD, HEAD, &json!([node]), None));

    let snapshot = fetch(&http).await.result.expect("snapshot is read");

    assert_eq!(
        snapshot.checks.first().map(|check| check.state.clone()),
        Some(CheckState::Unknown),
        "an unreadable context must block a passing verdict, not vanish"
    );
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

#[rstest]
#[case::bad_gateway(502, &[], FetchFailure::Transient)]
#[case::secondary_limit(403, &[("retry-after", "60")], FetchFailure::Transient)]
#[case::primary_limit(403, &[("x-ratelimit-remaining", "0")], FetchFailure::Transient)]
#[case::too_many_requests(429, &[("retry-after", "5")], FetchFailure::Transient)]
#[case::unauthorized(401, &[], FetchFailure::AccessDenied)]
#[case::forbidden(403, &[], FetchFailure::AccessDenied)]
#[case::teapot(418, &[], FetchFailure::Protocol)]
#[tokio::test]
async fn classifies_http_failures(
    #[case] status: u16,
    #[case] headers: &[(&str, &str)],
    #[case] expected: FetchFailure,
) {
    let http = FakeHttp::default();
    http.reply_with(status, headers, &json!({ "message": "no" }));
    assert_eq!(
        fetch(&http).await.result,
        Err(expected),
        "unexpected classification of HTTP {status}"
    );
}

#[rstest]
#[case::timeout(HttpError::Timeout, FetchFailure::Transient)]
#[case::transport(HttpError::Transport, FetchFailure::Transient)]
#[case::oversized(HttpError::BodyTooLarge, FetchFailure::Protocol)]
#[tokio::test]
async fn classifies_transport_failures(#[case] failure: HttpError, #[case] expected: FetchFailure) {
    let http = FakeHttp::default();
    http.fail(failure);
    assert_eq!(
        fetch(&http).await.result,
        Err(expected),
        "unexpected classification of {failure:?}"
    );
}

#[tokio::test]
async fn a_further_page_without_a_cursor_is_a_protocol_error() {
    let http = FakeHttp::default();
    let mut body = page(HEAD, HEAD, &json!([]), Some("c1"));
    *body
        .pointer_mut(concat!(
            "/data/repository/pullRequest/commits/nodes/0/commit",
            "/statusCheckRollup/contexts/pageInfo/endCursor"
        ))
        .expect("fixture has a cursor") = Value::Null;
    http.reply(200, &body);
    assert_eq!(
        fetch(&http).await.result,
        Err(FetchFailure::Protocol),
        "a page that cannot be followed must not be treated as the last"
    );
}

#[tokio::test]
async fn renews_a_token_that_is_about_to_expire() {
    let http = FakeHttp::default();
    http.reply(200, &page(HEAD, HEAD, &json!([]), None));
    let provider = FakeProvider::issuing("ghs_renewed");

    let fetched = fetch_with(&http, 120, provider).await;

    fetched.result.expect("snapshot is read");
    assert_eq!(
        fetched.renewals, 1,
        "a token within five minutes of expiry is renewed"
    );
    assert_eq!(
        http.sent()
            .first()
            .map(|request| request.authorization.clone()),
        Some("Bearer ghs_renewed".to_owned()),
        "the renewed token authenticates the read"
    );
}

#[rstest]
#[case::unavailable(AuthError::Unavailable, FetchFailure::Transient)]
#[case::rejected(AuthError::AppRejected, FetchFailure::AccessDenied)]
#[tokio::test]
async fn a_failed_renewal_is_classified(#[case] error: AuthError, #[case] expected: FetchFailure) {
    let http = FakeHttp::default();
    let provider = FakeProvider::failing(error);
    let fetched = fetch_with(&http, 120, provider).await;
    assert_eq!(
        fetched.result,
        Err(expected),
        "unexpected renewal classification"
    );
    assert!(
        http.sent().is_empty(),
        "nothing is read with an expiring token"
    );
}
