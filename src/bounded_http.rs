//! Build independent Hyper pools and bound ordinary response bodies.
//!
//! Adapters retain ownership of authentication, deadlines, error mapping and
//! retry policy. Long-lived event streams use their own incremental reader.

use std::time::Duration;

use http::{Response, header::CONTENT_LENGTH};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::{Body, Bytes};
use hyper_rustls::HttpsConnector;
use hyper_timeout::TimeoutConnector;
use hyper_util::client::legacy::{Client, connect::HttpConnector};
use hyper_util::rt::TokioExecutor;
use thiserror::Error;

/// The maximum body accepted for a single response.
pub(crate) const MAX_RESPONSE_BODY_BYTES: usize = 1024 * 1024;

/// Each call to the builder returns a separate connection pool.
pub(crate) type Pool<B = Full<Bytes>> = Client<TimeoutConnector<HttpsConnector<HttpConnector>>, B>;

/// Whether Hyper may retry a cancelled request on a stale pooled connection.
#[derive(Clone, Copy)]
pub(crate) enum RetryCancelled {
    /// Preserve the default behaviour for reads.
    Enabled,
    /// The reply adapter must never replay a write.
    Disabled,
}

/// Build one pool with the caller's connection deadline and retry policy.
pub(crate) fn client<B>(timeout: Option<Duration>, retries: RetryCancelled) -> Pool<B>
where
    B: Body + Send + Unpin + 'static,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let https = hyper_rustls::HttpsConnectorBuilder::new()
        .with_webpki_roots()
        .https_or_http()
        .enable_http1()
        .build();
    let mut connector = TimeoutConnector::new(https);
    connector.set_connect_timeout(timeout);
    Client::builder(TokioExecutor::new())
        .retry_canceled_requests(matches!(retries, RetryCancelled::Enabled))
        .build(connector)
}

/// Separate a permanent size violation from a broken connection.
#[derive(Debug, Error)]
pub(crate) enum BodyError {
    /// The advertised or observed body exceeds the collection limit.
    #[error("response body exceeds {MAX_RESPONSE_BODY_BYTES} bytes")]
    TooLarge,
    /// The peer or transport failed while delivering the body.
    #[error("response body read failed")]
    Read(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Reject excessive lengths before polling, and enforce the same bound on chunks.
pub(crate) async fn collect_bounded<B>(response: Response<B>) -> Result<Response<Bytes>, BodyError>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let (parts, body) = response.into_parts();
    if parts
        .headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|size| size > MAX_RESPONSE_BODY_BYTES as u64)
    {
        return Err(BodyError::TooLarge);
    }
    let bytes = Limited::new(body, MAX_RESPONSE_BODY_BYTES)
        .collect()
        .await
        .map_err(|error| {
            if error.is::<LengthLimitError>() {
                BodyError::TooLarge
            } else {
                BodyError::Read(error)
            }
        })?
        .to_bytes();
    Ok(Response::from_parts(parts, bytes))
}

#[cfg(test)]
mod tests {
    //! Exercise the body limit with and without a declared length.
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case(MAX_RESPONSE_BODY_BYTES, None, true)]
    #[case(MAX_RESPONSE_BODY_BYTES + 1, None, false)]
    #[case(0, Some(MAX_RESPONSE_BODY_BYTES + 1), false)]
    #[case(MAX_RESPONSE_BODY_BYTES + 1, Some(1), false)]
    #[tokio::test]
    async fn enforces_both_bounds(
        #[case] size: usize,
        #[case] declared: Option<usize>,
        #[case] accepted: bool,
    ) {
        let mut response = Response::builder();
        if let Some(value) = declared {
            response = response.header(CONTENT_LENGTH, value);
        }
        let response = response
            .body(Full::new(Bytes::from(vec![0; size])))
            .expect("valid response");
        let result = collect_bounded(response).await;
        if accepted {
            assert_eq!(
                result.expect("exact fit").body().len(),
                size,
                "body preserved"
            );
        } else {
            assert!(
                matches!(result, Err(BodyError::TooLarge)),
                "reject oversized response"
            );
        }
    }
}
