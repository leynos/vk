//! Reject malformed GitHub commit identities before producing a snapshot.

use rstest::rstest;
use serde_json::json;

use super::fetch;
use crate::github_app::http::fake::FakeHttp;
use crate::watch::reducer::FetchFailure;
use crate::watch::snapshot::fixtures::{HEAD, page};

#[rstest]
#[case::short("abc")]
#[case::non_hex("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz")]
#[tokio::test]
async fn refuses_malformed_github_base(#[case] base: &str) {
    let http = FakeHttp::default();
    let mut response = page(HEAD, HEAD, &json!([]), None);
    *response
        .pointer_mut("/data/repository/pullRequest/baseRefOid")
        .expect("base SHA is present") = json!(base);
    http.reply(200, &response);

    let fetched = fetch(&http).await;
    assert_eq!(
        fetched.result.err(),
        Some(FetchFailure::Protocol),
        "malformed base SHA must fail before producing a snapshot"
    );
    assert_eq!(fetched.graphql_requests, 1, "no further page is needed");
}

#[rstest]
#[case::later_base("/data/repository/pullRequest/baseRefOid")]
#[case::rollup("/data/repository/pullRequest/commits/nodes/0/commit/oid")]
#[tokio::test]
async fn malformed_continuation_sha_is_a_protocol_failure(#[case] field: &str) {
    let http = FakeHttp::default();
    http.reply(200, &page(HEAD, HEAD, &json!([]), Some("next")));
    let mut response = page(HEAD, HEAD, &json!([]), None);
    *response.pointer_mut(field).expect("fixture contains SHA") = json!("broken");
    http.reply(200, &response);
    let fetched = fetch(&http).await;
    assert_eq!(fetched.graphql_requests, 2, "must inspect the continuation");
    assert_eq!(
        fetched.result.err(),
        Some(FetchFailure::Protocol),
        "invalid SHA at {field}"
    );
}

#[rstest]
#[tokio::test]
async fn compares_normalized_page_identities() {
    use crate::watch::snapshot::{Completeness, fixtures::BASE};
    let http = FakeHttp::default();
    let head = "a".repeat(40);
    let mut first = page(&head.to_uppercase(), &head, &json!([]), Some("next"));
    *first
        .pointer_mut("/data/repository/pullRequest/baseRefOid")
        .expect("fixture contains base") = json!(BASE.to_uppercase());
    http.reply(200, &first);
    http.reply(200, &page(&head, &head.to_uppercase(), &json!([]), None));
    let fetched = fetch(&http).await;
    let snapshot = fetched.result.expect("both pages name the same commits");
    assert_eq!(
        snapshot.completeness,
        Completeness::Complete,
        "case must not interrupt traversal"
    );
    assert_eq!(fetched.graphql_requests, 2, "read both pages");
    assert_eq!(
        snapshot
            .base
            .sha
            .as_ref()
            .map(crate::watch::plan::CommitSha::as_str),
        Some(BASE),
        "normalize the base"
    );
    assert_eq!(snapshot.head_sha.as_str(), head, "normalize the head");
}
