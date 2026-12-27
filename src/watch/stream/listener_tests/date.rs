//! Check absolute retry dates at the listener boundary with a non-zero clock.

use std::time::Duration;

use serde_json::json;

use super::{LOST, Setting, listen, requests, subscribe_ok};
use crate::watch::budget::Pause;
use crate::watch::budget::fake::OpenBudget;
use crate::watch::http::fake::FakeHttp;

#[tokio::test]
async fn an_absolute_stream_refusal_waits_from_the_listener_clock() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    http.refuse_stream_with(
        403,
        &[("retry-after", "Thu, 01 Jan 1970 00:02:10 GMT")],
        &json!({}),
    );
    let budget = OpenBudget {
        elapsed: Duration::from_secs(100),
        ..OpenBudget::default()
    };
    let setting = Setting {
        budget: Some(&budget),
        initial_elapsed: Duration::from_secs(100),
        ..Setting::default()
    };

    let result = listen(&http, setting, 1).await;

    assert_eq!(result.signals, [LOST], "the refusal detaches the listener");
    assert_eq!(
        result.elapsed,
        Duration::from_secs(130),
        "the listener waits 30 seconds from its non-zero fake time"
    );
    let reports = budget.settled.borrow();
    assert_eq!(
        reports
            .get(1)
            .and_then(|report| report.as_ref())
            .and_then(|report| report.pause),
        Some(Pause::For(Duration::from_secs(30))),
        "the stream refusal is also settled using the budget's observation time"
    );
    assert_eq!(
        requests(&http),
        [
            "POST /event-subscriptions",
            "GET /event-subscriptions/sub_1/events"
        ],
        "one subscription and one refused stream are sent"
    );
}
