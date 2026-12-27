//! Script successive JSON responses for tests using the plain handler.

use super::utils::Handler;
use http_body_util::Full;
use hyper::{Response, StatusCode};
use std::collections::VecDeque;

/// Configure handler to respond with bodies sequentially.
///
/// # Errors
///
/// Returns an error when the handler lock is poisoned. Unexpected requests
/// receive a server error so an exhausted script cannot succeed.
pub fn set_sequential_responder(
    handler: &Handler,
    bodies: impl Into<Vec<String>>,
) -> std::io::Result<()> {
    let mut responses = VecDeque::from(bodies.into());
    *handler
        .lock()
        .map_err(|_| std::io::Error::other("poisoned handler"))? = Box::new(move |_req| {
        let Some(body) = responses.pop_front() else {
            let mut missing = Response::new(Full::from("response script exhausted"));
            *missing.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            return missing;
        };
        let mut response = Response::new(Full::from(body));
        response.headers_mut().insert(
            hyper::header::CONTENT_TYPE,
            hyper::header::HeaderValue::from_static("application/json"),
        );
        response
    });
    Ok(())
}
