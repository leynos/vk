//! Check that adapter deadlines and recovery windows use their own time sources.

use super::*;
use crate::reply::{core::AuthorKind, parse_reference};
use std::time::UNIX_EPOCH;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// Public link of the comment that the reply answers.
const TARGET: &str = "https://github.com/acme/widgets/pull/123#issuecomment-4002";
/// Long enough for an eager client to connect to a loopback listener.
const QUIET: Duration = Duration::from_millis(200);

/// Longer than the client's own limits, so their failures are reported first.
const EXCHANGE: Duration = Duration::from_secs(15);

/// Accept one request, read it whole, and acknowledge the write.
async fn acknowledge(listener: &TcpListener) -> String {
    let (mut stream, _) = listener.accept().await.expect("one connection");
    let mut received = Vec::new();
    while !received.ends_with(b"}") {
        let read = stream.read_buf(&mut received).await.expect("request bytes");
        assert!(read > 0, "the request ended before its body");
    }
    let body = json!({
        "id": 6001,
        "user": {"login": "writer", "type": "User", "id": 17},
        "body": "Applied.",
        "created_at": "2026-12-12T10:11:12Z",
        "html_url": "https://github.com/acme/widgets/pull/123#issuecomment-6001",
        "issue_url": "https://api.github.com/repos/acme/widgets/issues/123",
    })
    .to_string();
    let head = format!(
        "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all((head + &body).as_bytes())
        .await
        .expect("send the acknowledgement");
    String::from_utf8(received).expect("a textual request")
}

/// The service marks dispatch just before the first poll, so a request sent
/// any earlier would be reported as not posted.
#[tokio::test]
async fn preparing_a_post_sends_nothing_until_it_is_polled() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("loopback");
    let origin = format!("http://{}", listener.local_addr().expect("bound address"));
    let clock = Clock {
        now: Instant::now,
        wall: SystemTime::now,
    };
    let limits = (Duration::from_secs(5), Duration::from_secs(5));
    let api = ReplyHttpApi::new("fake-reply-token", &origin, limits, clock).expect("client");
    let reference = parse_reference(TARGET, None.into()).expect("valid reference");
    let target = Comment {
        id: 4002,
        number: 123,
        url: TARGET.to_owned(),
        author: "mona".to_owned(),
        mention_name: "mona".to_owned(),
        author_id: None,
        author_type: AuthorKind::User,
        kind: CommentKind::Issue,
        root_id: None,
        body: "Review".to_owned(),
    };
    let attempt = PostAttempt::new("Applied.");

    let write = api
        .prepare_post(&reference, &target, &attempt)
        .expect("a valid request");
    assert!(
        tokio::time::timeout(QUIET, listener.accept())
            .await
            .is_err(),
        "preparing must not connect"
    );
    assert_eq!(api.requests(), 0, "preparing must not count a request");

    // A write that fails before it connects leaves the listener waiting.
    let exchange = async { tokio::join!(write, acknowledge(&listener)) };
    let (stored, request) = tokio::time::timeout(EXCHANGE, exchange)
        .await
        .expect("the write must reach the listener");

    assert_eq!(
        stored.ok().map(|stored| stored.comment.id),
        Some(6001),
        "polling completes the same write"
    );
    assert!(
        request.starts_with("POST /repos/acme/widgets/issues/123/comments HTTP/1.1"),
        "the prepared request is the one sent: {request}"
    );
    assert_eq!(api.requests(), 1, "one write, counted once");
    assert!(
        tokio::time::timeout(QUIET, listener.accept())
            .await
            .is_err(),
        "the write is never repeated"
    );
}

#[tokio::test(start_paused = true)]
async fn deadline_uses_injected_monotonic_time() {
    let clock = Clock {
        now: || Instant::now() + Duration::from_secs(7),
        wall: || UNIX_EPOCH,
    };
    let expected = Instant::now() + Duration::from_secs(10);
    let deadline = clock
        .request_deadline(Duration::from_secs(3))
        .expect("short timeout");
    assert_eq!(
        deadline, expected,
        "deadline must use the injected time base"
    );
}

#[test]
fn recovery_listing_formats_the_supplied_cutoff() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::DATE,
        http::HeaderValue::from_static("Sat, 12 Dec 2026 10:11:12 GMT"),
    );
    let anchor = server_time(&headers).expect("valid HTTP date");
    assert_eq!(
        listing_since(Listing::Recent(anchor)),
        "&since=2026-12-12T10:11:12Z",
        "the adapter must not apply the skew allowance again"
    );
    assert_eq!(
        listing_since(Listing::All),
        "",
        "duplicate search needs every page"
    );
}

#[test]
fn invalid_server_time_cannot_anchor_reconciliation() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::DATE,
        http::HeaderValue::from_static("invalid-date"),
    );
    assert_eq!(
        server_time(&headers),
        None,
        "an invalid date must not fall back to a local clock"
    );
}
