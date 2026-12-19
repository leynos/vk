//! Loopback GitHub adapter with scriptable failures and a redacted request log.

use std::io;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use http::{Request, Response};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};

/// Tracking ID of a previous attempt.
pub(super) const PREVIOUS: &str = "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a";
/// Sent only to the loopback server.
pub(super) const CREDENTIAL: &str = "fake-reply-token";
/// API route for top-level replies.
pub(super) const ISSUE: &str = "/repos/acme/widgets/issues/123/comments";
/// API route for replies inside the intended review thread.
pub(super) const INLINE: &str = "/repos/acme/widgets/pulls/123/comments/5001/replies";

/// Every observed request, without credentials.
#[derive(Default)]
pub(super) struct Record {
    /// Methods and paths in request order.
    pub(super) routes: Vec<String>,
    /// Number of credentials or version headers that failed validation.
    pub(super) bad_headers: usize,
    /// Content submitted in the last POST.
    pub(super) body: String,
}

/// Shared state of a single scenario.
struct Github {
    /// Which precondition is under test.
    case: String,
    /// An independent listening socket for redirect tests.
    destination: String,
    /// Requests observed by the server.
    record: Arc<Mutex<Record>>,
}

/// Serve until the test's private single-thread runtime is dropped.
pub(super) async fn serve(
    listener: TcpListener,
    destination: String,
    case: String,
    record: Arc<Mutex<Record>>,
) -> io::Result<()> {
    let github = Github {
        case,
        destination,
        record,
    };
    let listener = tokio::net::TcpListener::from_std(listener)?;
    loop {
        let (stream, _) = listener.accept().await?;
        let handler = service_fn(|request| github.respond(request));
        // A deliberate disconnect is local to this request.
        let _ = hyper::server::conn::http1::Builder::new()
            .keep_alive(false)
            .serve_connection(TokioIo::new(stream), handler)
            .await;
    }
}

/// Response body type used by the HTTP test adapter.
type Reply = Response<http_body_util::combinators::BoxBody<Bytes, io::Error>>;

/// Adapt a complete response to the same type as a broken body.
fn complete(body: Bytes) -> http_body_util::combinators::BoxBody<Bytes, io::Error> {
    Full::new(body).map_err(|never| match never {}).boxed()
}

/// Deliver response headers and a partial frame before delaying or closing.
fn partial(status: u16, truncated: bool) -> io::Result<Reply> {
    use futures::{StreamExt, stream};
    use hyper::body::Frame;

    let first = stream::iter([Ok(Frame::data(Bytes::from_static(b"{")))]);
    let end = stream::once(async move {
        if !truncated {
            return std::future::pending().await;
        }
        // Give Hyper a scheduling boundary to flush the response headers.
        tokio::task::yield_now().await;
        Err(io::Error::from(io::ErrorKind::UnexpectedEof))
    });
    let body = http_body_util::StreamBody::new(first.chain(end));
    Response::builder()
        .status(status)
        .body(BodyExt::boxed(body))
        .map_err(io::Error::other)
}

/// Encode a GitHub document with a deterministic clock.
fn response(status: u16, document: &Value) -> io::Result<Reply> {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .header("date", "Sat, 12 Dec 2026 10:11:12 GMT")
        .body(complete(Bytes::from(document.to_string())))
        .map_err(io::Error::other)
}

/// Derive only the header validity flag before storing the request.
fn correct_headers(headers: &http::HeaderMap) -> bool {
    let auth = headers
        .get("authorization")
        .and_then(|header| header.to_str().ok());
    let version = headers
        .get("x-github-api-version")
        .and_then(|header| header.to_str().ok());
    auth == Some(format!("Bearer {CREDENTIAL}").as_str()) && version == Some("2022-11-28")
}

impl Github {
    /// Save the route and the submitted message before simulating any failure.
    async fn respond(&self, request: Request<Incoming>) -> io::Result<Reply> {
        let (parts, incoming) = request.into_parts();
        let bytes = Limited::new(incoming, 65_536)
            .collect()
            .await
            .map_err(io::Error::other)?
            .to_bytes();
        let reply = self.record_and_respond(&parts, &bytes)?;
        if self.case == "a stalled identity" {
            return std::future::pending().await;
        }
        if self.case == "a stalled POST" && reply.status() == 201 {
            return std::future::pending().await;
        }
        Ok(reply)
    }

    /// Release the log lock before simulating a stalled response.
    fn record_and_respond(&self, parts: &http::request::Parts, bytes: &[u8]) -> io::Result<Reply> {
        let mut record = self
            .record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = parts.uri.path();
        record.routes.push(format!("{} {path}", parts.method));
        record.bad_headers += usize::from(!correct_headers(&parts.headers));
        if parts.method == http::Method::POST {
            let data: Value = serde_json::from_slice(bytes)?;
            data.get("body")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .clone_into(&mut record.body);
            return self.post(path, &record.body);
        }
        if path == ISSUE && self.case.starts_with("listing ") {
            return self.page(parts.uri.query().unwrap_or_default());
        }
        self.read(path, &record.body)
    }

    /// Serve the requested resource without inventing one for an unexpected URL.
    fn read(&self, path: &str, body: &str) -> io::Result<Reply> {
        let document = match path {
            "/user" => return self.identity(),
            "/repos/acme/widgets/issues/comments/4001" => {
                comment(4001, "coderabbitai[bot]", None, "Review")
            }
            "/repos/acme/widgets/issues/comments/4002" if self.case == "same author" => {
                comment(4002, "writer", None, "Review")
            }
            "/repos/acme/widgets/issues/comments/4002" => comment(4002, "mona", None, "Review"),
            "/repos/acme/widgets/pulls/comments/5002" => {
                comment(5002, "mona", Some(5001), "Review")
            }
            "/repos/acme/widgets/issues/comments/6001" => self.stored(body, None),
            "/repos/acme/widgets/pulls/comments/6001" => self.stored(body, Some(5001)),
            ISSUE if self.case == "a stored write and a disconnect" => {
                // A different account copied the body before reconciliation.
                json!([
                    comment(6002, "other", None, body),
                    comment(6001, "writer", None, body)
                ])
            }
            ISSUE => json!([]),
            "/repos/acme/widgets/pulls/123/comments" if self.case == "an incomplete listing" => {
                return response(503, &json!({}));
            }
            "/repos/acme/widgets/pulls/123/comments" => self.thread(),
            _ => return response(404, &json!({})),
        };
        response(200, &document)
    }

    /// Send full pages, using a second origin as a trap for Link followers.
    fn page(&self, query: &str) -> io::Result<Reply> {
        let mut prior = comment(6001, "writer", None, "Earlier comment");
        if self.case == "listing null body" {
            if let Some(fields) = prior.as_object_mut() {
                fields.insert("body".into(), Value::Null);
            }
            return response(200, &json!([prior]));
        }
        let final_page = query.split('&').any(|part| part == "page=20");
        let mut items = vec![prior; 99];
        let last = if final_page {
            format!(
                "@mona https://github.com/acme/widgets/pull/123#issuecomment-4002\n\nApplied.\n\n<!-- vk-reply:{PREVIOUS} -->"
            )
        } else {
            String::new()
        };
        items.push(comment(6002, "writer", None, &last));
        let mut result = response(200, &Value::Array(items))?;
        if !final_page || self.case == "listing overflow" {
            let next = format!("<{}>; rel=\"next\"", self.destination);
            result.headers_mut().insert(
                http::header::LINK,
                http::HeaderValue::from_str(&next).map_err(io::Error::other)?,
            );
        }
        Ok(result)
    }

    /// Alter only the independent read so the POST still appears successful.
    fn stored(&self, body: &str, root: Option<u64>) -> Value {
        match self.case.as_str() {
            "a missing server timestamp" => {
                let mut stored = comment(6001, "writer", root, body);
                if let Some(fields) = stored.as_object_mut() {
                    fields.remove("created_at");
                }
                stored
            }
            "an altered read-back" => comment(6001, "writer", root, "Changed."),
            "a misplaced read-back" => comment(6001, "writer", Some(5000), body),
            _ => comment(6001, "writer", root, body),
        }
    }

    /// Supply a mismatched identity or a redirect before the target read.
    fn identity(&self) -> io::Result<Reply> {
        if let Some(status) = self.case.strip_prefix("preflight status ") {
            return scripted_failure(status);
        }
        if self.case == "a redirect" {
            return Response::builder()
                .status(307)
                .header("location", &self.destination)
                .body(complete(Bytes::new()))
                .map_err(io::Error::other);
        }
        let login = if self.case == "the lifecycle account" {
            "Octocat"
        } else {
            "writer"
        };
        response(200, &json!({"login": login, "id": 17, "type": "User"}))
    }

    /// Include the echo first so a premature conflict verdict fails the test.
    fn thread(&self) -> Value {
        let message = format!("Applied.\n\n<!-- vk-reply:{PREVIOUS} -->");
        if self.case == "an identical reply under another root" {
            return json!([comment(6001, "writer", Some(5000), &message)]);
        }
        json!([
            comment(6002, "mona", Some(5001), PREVIOUS),
            comment(6001, "writer", Some(5001), &message)
        ])
    }

    /// A dropped connection has no HTTP status or body for the caller to trust.
    fn post(&self, path: &str, body: &str) -> io::Result<Reply> {
        if self.case == "post status 303" {
            return Response::builder()
                .status(303)
                .header("location", &self.destination)
                .body(complete(Bytes::new()))
                .map_err(io::Error::other);
        }
        if let Some(status) = self.case.strip_prefix("post status ") {
            return scripted_failure(status);
        }
        match self.case.as_str() {
            "a target deleted just before posting" => {
                return response(404, &json!({"message":"Not Found"}));
            }
            "a rate limit" => {
                let mut reply = response(403, &json!({"message":"slow down"}))?;
                reply
                    .headers_mut()
                    .insert("retry-after", http::HeaderValue::from_static("60"));
                return Ok(reply);
            }
            "a stored write and a disconnect" | "a disconnect without storage" => {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            _ => {}
        }
        let root = match path {
            ISSUE => None,
            INLINE => Some(5001),
            _ => return response(404, &json!({})),
        };
        let mut stored = comment(6001, "writer", root, body);
        if let Some(url) = self.case.strip_prefix("recovery ")
            && let Some(fields) = stored.as_object_mut()
        {
            fields.insert("html_url".into(), json!(url));
            fields.remove("created_at");
        }
        response(201, &stored)
    }
}

/// A GitHub comment has an API owner URL and a separate public permalink.
fn comment(id: u64, login: &str, root: Option<u64>, body: &str) -> Value {
    let fragment = root.map_or_else(
        || format!("issuecomment-{id}"),
        |_| format!("discussion_r{id}"),
    );
    let kind = if login.ends_with("[bot]") {
        "Bot"
    } else {
        "User"
    };
    let mut data = json!({
        "id": id,
        "user": {"login": login, "type": kind, "id": if login == "writer" { 17 } else { 19 }},
        "body": body, "created_at": "2026-12-12T10:11:12Z", "updated_at": "2026-12-12T10:11:12Z",
        "html_url": format!("https://github.com/acme/widgets/pull/123#{fragment}")
    });
    if let Some(fields) = data.as_object_mut() {
        if let Some(parent) = root {
            fields.insert(
                "pull_request_url".into(),
                json!("https://api.github.com/repos/acme/widgets/pulls/123"),
            );
            fields.insert("in_reply_to_id".into(), json!(parent));
        } else {
            fields.insert(
                "issue_url".into(),
                json!("https://api.github.com/repos/acme/widgets/issues/123"),
            );
        }
    }
    data
}

/// Exercise status classification independently of GitHub error prose.
fn scripted_failure(script: &str) -> io::Result<Reply> {
    let (status, signal) = script.split_once(' ').unwrap_or((script, ""));
    let status = status.parse::<u16>().map_err(io::Error::other)?;
    if signal == "stalled limit" {
        let mut reply = partial(status, false)?;
        reply
            .headers_mut()
            .insert("retry-after", http::HeaderValue::from_static("60"));
        return Ok(reply);
    }
    if matches!(signal, "truncated" | "stalled") {
        return partial(status, signal == "truncated");
    }
    let message = if signal == "message" {
        "secondary RATE LIMIT, fixture-detail"
    } else {
        "fixture-detail"
    };
    let mut reply = response(status, &json!({"message": message}))?;
    if signal == "remaining" {
        reply
            .headers_mut()
            .insert("x-ratelimit-remaining", http::HeaderValue::from_static("0"));
    }
    Ok(reply)
}
