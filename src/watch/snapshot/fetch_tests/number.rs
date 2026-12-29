//! Check pull request number conversion at the GraphQL wire boundary.

use serde_json::json;

use super::fetch_number;
use crate::watch::http::fake::FakeHttp;
use crate::watch::reducer::FetchFailure;
use crate::watch::snapshot::fixtures::{HEAD, check_run, page};

#[tokio::test]
async fn oversized_number_is_a_local_request_error() {
    let http = FakeHttp::default();
    let fetched = fetch_number(&http, u64::MAX).await;
    assert_eq!(
        fetched.result.expect_err("number exceeds the wire type"),
        FetchFailure::InvalidRequest,
        "local conversion failed"
    );
    assert_eq!(http.sent(), [], "no request should reach GitHub");
}

proptest::proptest! {
    #[test]
    fn numeric_conversion_respects_the_wire_range(number in proptest::prelude::any::<u64>()) {
        let http = FakeHttp::default();
        http.reply(200, &page(HEAD, HEAD, &json!([check_run("build", "COMPLETED", Some("SUCCESS"))]), None));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        let fetched = runtime.block_on(fetch_number(&http, number));
        if number > i64::MAX as u64 {
            proptest::prop_assert!(matches!(fetched.result, Err(FetchFailure::InvalidRequest)));
            proptest::prop_assert!(http.sent().is_empty());
        } else {
            proptest::prop_assert!(fetched.result.is_ok());
            proptest::prop_assert_eq!(http.sent().len(), 1);
        }
    }
}
