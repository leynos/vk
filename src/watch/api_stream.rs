//! Stream opening and single settlement of refusal evidence.

use super::{ApiClient, ApiError, Call, HttpError, HttpPort, Opened, Secret, StreamPort};
use crate::watch::budget::{Bucket, Family, rate_report};
use crate::watch::telemetry::RequestRecord;
use http::{HeaderValue, header::ACCEPT};
use tracing::Instrument;

impl<H: HttpPort + StreamPort> ApiClient<'_, H> {
    /// Ask for the event stream at `path`.
    ///
    /// Opening a stream is one REST request: it is admitted and counted
    /// like any other. The events that follow cost nothing.
    pub(crate) async fn open_stream(
        &self,
        path: &str,
        credential: &Secret,
    ) -> Result<Opened<H::Body>, ApiError> {
        let mut request = self.build(&Call::get(path), credential)?;
        request
            .headers_mut()
            .insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        let bucket = Bucket {
            account: credential.account,
            family: Family::Rest,
        };
        let reservation = self.admit(bucket).await?;
        let record = RequestRecord::start("stream");
        let span = tracing::debug_span!("watch_request", family = "stream");
        let mut outcome = self.http.open(request).instrument(span).await;
        if let Err(HttpError::RateLimited(failure)) = &mut outcome {
            failure.observed = self.observed_at();
        }
        // Only a refusal is a whole response whose headers can be read.
        let (report, ended, status) = match &outcome {
            Ok(Opened::Refused(response)) => {
                let status = Some(response.status().as_u16());
                (
                    Some(rate_report(response, self.observed_at())),
                    "response",
                    status,
                )
            }
            Ok(Opened::Stream(_)) => (None, "stream", None),
            Err(HttpError::RateLimited(failure)) => (
                Some(rate_report(&failure.response(), failure.observed)),
                "rate_limited_body",
                Some(failure.status.as_u16()),
            ),
            Err(error) => (None, error.as_str(), None),
        };
        record.finish(ended, status);
        self.settle(reservation, report.as_ref(), "stream");
        Ok(outcome?)
    }
}
