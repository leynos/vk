//! Verify settlement at the boundary where requests meet the shared ledger.
use super::*;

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
