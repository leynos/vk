//! Assertions for the REST request emitted by an end-to-end reply resolution.

use bytes::Bytes;
use hyper::{
    Request,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE},
};

/// Verify the body and each required header, including a single User-Agent.
pub(super) fn assert_reply_request(req: &Request<Bytes>) {
    let user_agents = req
        .headers()
        .get_all("user-agent")
        .iter()
        .collect::<Vec<_>>();
    assert_eq!(
        user_agents,
        [concat!("vk/", env!("CARGO_PKG_VERSION"))],
        "send the VK release exactly once"
    );
    assert_eq!(
        req.body().as_ref(),
        br#"{"body":"done"}"#,
        "reply body contains the requested message"
    );
    assert_eq!(
        req.headers().get(AUTHORIZATION).expect("authorization"),
        "Bearer dummy",
        "reply authorization carries the supplied bearer token"
    );
    assert_eq!(
        req.headers().get(ACCEPT).expect("accept"),
        "application/vnd.github+json",
        "reply accepts the GitHub JSON representation"
    );
    assert_eq!(
        req.headers()
            .get("x-github-api-version")
            .expect("GitHub API version"),
        "2022-11-28",
        "reply pins the supported GitHub API version"
    );
    assert_eq!(
        req.headers().get(CONTENT_TYPE).expect("content type"),
        "application/json",
        "reply declares its JSON request body"
    );
}
