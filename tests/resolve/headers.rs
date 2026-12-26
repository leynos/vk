//! Wire contract for the optional REST reply.

use bytes::Bytes;
use hyper::{
    Request,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE},
};

pub(super) fn assert_reply_request(req: &Request<Bytes>) {
    assert_eq!(
        req.headers().get("user-agent").expect("user agent"),
        concat!("vk/", env!("CARGO_PKG_VERSION")),
        "send the VK release"
    );
    assert_eq!(
        req.body().as_ref(),
        br#"{"body":"done"}"#,
        "send the requested body"
    );
    assert_eq!(
        req.headers().get(AUTHORIZATION).expect("authorization"),
        "Bearer dummy",
        "authenticate as the supplied account"
    );
    assert_eq!(
        req.headers().get(ACCEPT).expect("accept"),
        "application/vnd.github+json",
        "negotiate GitHub JSON"
    );
    assert_eq!(
        req.headers()
            .get("x-github-api-version")
            .expect("GitHub API version"),
        "2022-11-28",
        "pin the API version"
    );
    assert_eq!(
        req.headers().get(CONTENT_TYPE).expect("content type"),
        "application/json",
        "identify the JSON reply body"
    );
}
