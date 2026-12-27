//! Check response observation time at the watch budget boundary.

use super::{ApiClient, FakeHttp, Pause, client_parts, installation_token};
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn an_absolute_pause_uses_the_budget_clock() {
    let http = FakeHttp::default();
    http.reply_with(
        403,
        &[("retry-after", "Thu, 01 Jan 1970 00:02:10 GMT")],
        &json!({}),
    );
    let (origin, counts, mut budget) = client_parts();
    budget.elapsed = Duration::from_secs(100);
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
        "the date is 30 seconds after the budget observation at 100 seconds"
    );
}
