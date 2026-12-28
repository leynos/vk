//! Script successive JSON responses for tests using the plain handler.
//!
//! Replaces the sibling utility's shared handler with a queue of response
//! bodies, so each loopback request consumes one scripted JSON response.

use super::utils::Handler;
use http_body_util::Full;
use hyper::{Response, StatusCode};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

/// Configure handler to respond with bodies sequentially.
///
/// # Panics
///
/// Panics if a response body is missing or if building the response fails.
pub fn set_sequential_responder(handler: &Handler, bodies: impl Into<Vec<String>>) {
    let responses = Arc::new(Mutex::new(VecDeque::from(bodies.into())));
    let responses_clone = Arc::clone(&responses);
    *handler.lock().expect("lock handler") = Box::new(move |_req| {
        let body = responses_clone
            .lock()
            .expect("lock responses")
            .pop_front()
            .expect("response");
        Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "application/json")
            .body(Full::from(body))
            .expect("build response")
    });
}
