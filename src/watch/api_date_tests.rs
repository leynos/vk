//! Check response observation time at the watch budget boundary.

use super::{ApiClient, FakeHttp, Pause, client_parts, installation_token};
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn an_absolute_pause_uses_the_budget_clock() {
    let http = FakeHttp::default();
    http.reply_with(
        403,
        &[("retry-after", "Thu, 01 Jan 1970 00:00:30 GMT")],
        &json!({}),
    );
    let (origin, counts, budget) = client_parts();
    let api = ApiClient::new(&http, &origin, &counts, &budget);
    api.get("/rate_limit", &installation_token())
        .await
        .expect("the refusal is an HTTP response");
    let reports = budget.settled.borrow();
    let report = reports
        .first()
        .and_then(Option::as_ref)
        .expect("settled response");
    assert_eq!(
        report.pause,
        Some(Pause::For(Duration::from_secs(30))),
        "the test budget observes the response at the Unix epoch"
    );
}
