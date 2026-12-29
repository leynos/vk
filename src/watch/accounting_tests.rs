//! Verify settlement at the boundary where requests meet the shared ledger.
use super::*;
use crate::watch::budget::{DeferralReason, FileBudget, LedgerStore, Reserves};
use crate::watch::clock::fake::FakeClock;
use ortho_config::MapEnv;
use tempfile::TempDir;

#[rstest]
#[tokio::test]
async fn successful_stream_headers_and_graphql_cost_reach_the_budget() {
    let http = FakeHttp::default();
    let head = http::Response::builder()
        .header("x-ratelimit-remaining", "321")
        .body(hyper::body::Bytes::new())
        .expect("valid response head");
    http.stream_with_head(head, FakeBody::silent(&[]))
        .reply(200, &json!({"data":{"rateLimit":{"cost":7}}}));
    let (origin, counts, budget) = client_parts();
    let client = ApiClient::new(&http, &origin, &counts, &budget);
    let token = installation_token();
    let _stream = client
        .open_stream("/events", &token)
        .await
        .expect("open stream");
    client
        .graphql(&token, &json!({}))
        .await
        .expect("read rollup");
    let reports = budget.settled.borrow();
    let [Some(stream), Some(query)] = reports.as_slice() else {
        panic!("both requests must settle, got {reports:?}")
    };
    assert_eq!(
        stream.remaining,
        Some(321),
        "opening a stream must update REST quota before reading any event"
    );
    assert_eq!(
        query.points,
        Some(7),
        "the query cost must reach settlement"
    );
}

#[rstest]
#[tokio::test]
async fn opening_a_stream_reduces_the_shared_rest_allowance() {
    let state_home = TempDir::new().expect("create state home");
    let home = state_home.path().to_str().expect("state home is UTF-8");
    let store = LedgerStore::locate(&MapEnv::new().with_var("XDG_STATE_HOME", home));
    let clock = FakeClock::new();
    let budget = FileBudget::new(
        store,
        &clock,
        ("api.github.com", "6169914"),
        Reserves {
            rest: 100,
            graphql: 50,
        },
    );
    let http = FakeHttp::default();
    let head = http::Response::builder()
        .header("x-ratelimit-remaining", "100")
        .header("x-ratelimit-reset", "3600")
        .body(hyper::body::Bytes::new())
        .expect("valid response head");
    http.stream_with_head(head, FakeBody::silent(&[]));
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let client = ApiClient::new(&http, &origin, &counts, &budget);
    let token = installation_token();
    let _stream = client
        .open_stream("/events", &token)
        .await
        .expect("open stream");
    let refusal = client.get("/repos/o/r", &token).await;
    assert!(
        matches!(&refusal, Err(ApiError::Deferred(deferral)) if deferral.reason == DeferralReason::Reserve),
        "a stream opening at the REST reserve must defer the next request: {refusal:?}"
    );
}
