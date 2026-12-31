//! Failed body reads preserve rate-limit evidence through API settlement.

use super::{ApiClient, ApiError, ApiOrigin, RequestCounts, Secret};
use crate::watch::budget::fake::OpenBudget;
use crate::watch::budget::{Admission, Bucket, Budget, Pause, RateReport, Reservation};
use crate::watch::http::fake::{FakeBody, FakeHttp};
use crate::watch::http::{HttpError, HttpPort, LimitedBody, Opened, StreamPort};
use http::{HeaderMap, HeaderValue, StatusCode};
use std::time::{Duration, UNIX_EPOCH};

#[tokio::test]
async fn body_failure_settles_one_authoritative_refusal() {
    let http = FakeHttp::default();
    let mut headers = HeaderMap::new();
    headers.insert("retry-after", HeaderValue::from_static("120"));
    http.fail(HttpError::RateLimited(Box::new(LimitedBody {
        status: StatusCode::TOO_MANY_REQUESTS,
        headers,
        failure: HttpError::Timeout,
        observed: UNIX_EPOCH,
    })));
    let origin = ApiOrigin::parse("http://127.0.0.1:8080").expect("valid origin");
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let api = ApiClient::new(&http, &origin, &counts, &budget);
    let token = Secret::installation_token("test".to_owned(), 1);
    let outcome = api.get("/rate_limit", &token).await;
    assert!(
        matches!(outcome, Err(ApiError::Http(HttpError::RateLimited(_)))),
        "failed body must remain explicit through API orchestration"
    );
    let reports = budget.settled.borrow();
    assert_eq!(reports.len(), 1, "one attempted request must settle once");
    assert_eq!(
        reports
            .first()
            .copied()
            .flatten()
            .and_then(|report| report.pause),
        Some(Pause::For(Duration::from_secs(120))),
        "settlement must retain the refusal pause"
    );
}

/// Reuse admission recording while controlling the wall time seen by the adapter.
struct ObservedBudget(OpenBudget);

impl Budget for ObservedBudget {
    fn observed_at(&self) -> std::time::SystemTime {
        UNIX_EPOCH + Duration::from_secs(60)
    }

    fn reserve(&self, bucket: Bucket) -> Admission<'_> {
        self.0.reserve(bucket)
    }

    fn settle(&self, reservation: Reservation, report: Option<&RateReport>) {
        self.0.settle(reservation, report);
    }
}

/// Use the same scripted refusals for ordinary requests and stream opening.
struct RefusalHttp(FakeHttp);

impl HttpPort for RefusalHttp {
    async fn send(
        &self,
        request: http::Request<bytes::Bytes>,
    ) -> Result<http::Response<bytes::Bytes>, HttpError> {
        self.0.send(request).await
    }
}

impl StreamPort for RefusalHttp {
    type Body = FakeBody;

    async fn open(
        &self,
        request: http::Request<bytes::Bytes>,
    ) -> Result<Opened<Self::Body>, HttpError> {
        self.0.send(request).await.map(Opened::Refused)
    }
}

#[rstest::rstest]
#[case::complete_body(false)]
#[case::failed_body(true)]
#[tokio::test]
async fn api_uses_the_budget_clock_for_date_form_hints(
    #[case] failed_body: bool,
    #[values(false, true)] opening: bool,
) {
    let http = RefusalHttp(FakeHttp::default());
    let date = "Thu, 01 Jan 1970 00:02:00 GMT";
    if failed_body {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", HeaderValue::from_static(date));
        http.0.fail(HttpError::RateLimited(Box::new(LimitedBody {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers,
            failure: HttpError::Timeout,
            observed: UNIX_EPOCH,
        })));
    } else {
        http.0
            .reply_with(429, &[("retry-after", date)], &serde_json::json!({}));
    }
    let origin = ApiOrigin::parse("http://127.0.0.1:8080").expect("valid origin");
    let counts = RequestCounts::default();
    let budget = ObservedBudget(OpenBudget::default());
    let api = ApiClient::new(&http, &origin, &counts, &budget);
    let token = Secret::installation_token("test".to_owned(), 1);
    let failed = if opening {
        api.open_stream("/events", &token).await.is_err()
    } else {
        api.get("/rate_limit", &token).await.is_err()
    };
    assert_eq!(failed, failed_body, "a body failure must remain explicit");
    let reports = budget.0.settled.borrow();
    assert_eq!(reports.len(), 1, "date-form refusal must settle once");
    assert_eq!(
        reports
            .first()
            .copied()
            .flatten()
            .and_then(|report| report.pause),
        Some(Pause::For(Duration::from_secs(60))),
        "API settlement must use the injected 60-second observation time"
    );
}
