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

#[path = "github/model.rs"]
mod model;

use model::{comment, scripted_failure};

/// Tracking ID of a previous attempt.
pub(super) const PREVIOUS: &str = "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a";
/// Bearer token for the first synthetic posting account.
pub(super) const CREDENTIAL_A: &str = "fake-reply-token";
/// Bearer token for the second synthetic posting account.
pub(super) const CREDENTIAL_B: &str = "fake-reply-token-b";
/// Backwards-compatible alias for the first synthetic credential.
pub(super) const CREDENTIAL: &str = CREDENTIAL_A;
/// Login for the first synthetic credential.
pub(super) const LOGIN_A: &str = "writer";
/// Login for the second synthetic credential.
pub(super) const LOGIN_B: &str = "writer-b";
/// Pool filename for the first synthetic credential.
pub(super) const NAME_A: &str = "reply-reviewer-a";
/// Pool filename for the second synthetic credential.
pub(super) const NAME_B: &str = "reply-reviewer-b";
/// Fixture label for the first credential, never its bearer value.
pub(super) const LABEL_A: &str = "a";
/// Fixture label for the second credential, never its bearer value.
pub(super) const LABEL_B: &str = "b";
/// API route for top-level replies.
pub(super) const ISSUE: &str = "/repos/acme/widgets/issues/123/comments";
/// API route for replies inside the intended review thread.
pub(super) const INLINE: &str = "/repos/acme/widgets/pulls/123/comments/5001/replies";

/// Every observed request, without credentials.
#[derive(Default)]
pub(super) struct Record {
    /// Methods and paths in request order.
    pub(super) routes: Vec<String>,
    /// Synthetic credential labels in request order, never bearer values.
    pub(super) credentials: Vec<&'static str>,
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

/// Request fields needed to synthesize a read response.
#[derive(Clone, Copy)]
struct ReadRequest<'a> {
    /// Requested API path.
    path: &'a str,
    /// Last submitted comment body.
    body: &'a str,
    /// Fixture login for the credential.
    login: &'static str,
    /// Credential label, when recognized.
    label: Option<&'static str>,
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

/// Identify which synthetic credential a request used without retaining its value.
fn credential_label(headers: &http::HeaderMap) -> Option<&'static str> {
    let auth = headers
        .get("authorization")
        .and_then(|header| header.to_str().ok())?;
    let token = auth.strip_prefix("Bearer ")?;
    match token {
        value if value == CREDENTIAL_A => Some(LABEL_A),
        value if value == CREDENTIAL_B => Some(LABEL_B),
        _ => None,
    }
}

/// Check the pinned GitHub API version header.
fn has_api_version(headers: &http::HeaderMap) -> bool {
    headers
        .get("x-github-api-version")
        .and_then(|header| header.to_str().ok())
        == Some("2022-11-28")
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
        let path = parts.uri.path();
        let label = credential_label(&parts.headers);
        let login = self.login(label);
        let mut record = self
            .record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        record.routes.push(format!("{} {path}", parts.method));
        record.credentials.push(label.unwrap_or("invalid"));
        record.bad_headers += usize::from(label.is_none() || !has_api_version(&parts.headers));
        if parts.method == http::Method::POST {
            let data: Value = serde_json::from_slice(bytes)?;
            data.get("body")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .clone_into(&mut record.body);
            return self.post(path, &record.body, login);
        }
        if path == ISSUE && self.case.starts_with("listing ") {
            return self.page(parts.uri.query().unwrap_or_default());
        }
        self.read(ReadRequest {
            path,
            body: &record.body,
            login,
            label,
        })
    }

    /// Map a synthetic credential label to its fixture login.
    fn login(&self, label: Option<&str>) -> &'static str {
        if self.case == "the lifecycle account" {
            return "Octocat";
        }
        match label {
            Some(value) if value == LABEL_B => LOGIN_B,
            _ => LOGIN_A,
        }
    }

    /// Serve the requested resource without inventing one for an unexpected URL.
    fn read(&self, request: ReadRequest<'_>) -> io::Result<Reply> {
        let ReadRequest {
            path,
            body,
            login,
            label,
        } = request;
        let document = match path {
            "/user" => return self.identity(login, label),
            "/repos/acme/widgets/issues/comments/4001" => {
                comment(4001, "coderabbitai[bot]", None, "Review")
            }
            "/repos/acme/widgets/issues/comments/4002" if self.case == "a different comment" => {
                comment(4003, "mona", None, "Review")
            }
            "/repos/acme/widgets/issues/comments/4002" if self.case == "same author" => {
                comment(4002, login, None, "Review")
            }
            "/repos/acme/widgets/issues/comments/4002" => comment(4002, "mona", None, "Review"),
            "/repos/acme/widgets/pulls/comments/5002" => {
                comment(5002, "mona", Some(5001), "Review")
            }
            "/repos/acme/widgets/issues/comments/6001" => self.stored(body, None, login),
            "/repos/acme/widgets/pulls/comments/6001" => self.stored(body, Some(5001), login),
            ISSUE if self.case == "a stored write and a disconnect" => {
                // A different account copied the body before reconciliation.
                json!([
                    comment(6002, other_login(login), None, body),
                    comment(6001, login, None, body)
                ])
            }
            ISSUE if self.case == "a copied write and a disconnect" => {
                json!([comment(6002, other_login(login), None, body)])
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
        let mut prior = comment(6001, LOGIN_A, None, "Earlier comment");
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
        items.push(comment(6002, LOGIN_A, None, &last));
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
    fn stored(&self, body: &str, root: Option<u64>, login: &'static str) -> Value {
        match self.case.as_str() {
            "a missing server timestamp" => {
                let mut stored = comment(6001, login, root, body);
                if let Some(fields) = stored.as_object_mut() {
                    fields.remove("created_at");
                }
                stored
            }
            "an altered read-back" => comment(6001, login, root, "Changed."),
            "a misplaced read-back" => comment(6001, login, Some(5000), body),
            _ => comment(6001, login, root, body),
        }
    }

    /// Supply a mismatched identity or a redirect before the target read.
    fn identity(&self, login: &'static str, label: Option<&'static str>) -> io::Result<Reply> {
        if let Some(status) = self.case.strip_prefix("preflight status ") {
            return scripted_failure(status);
        }
        if self.case == "a selected preflight refusal" && label == Some(LABEL_A) {
            return scripted_failure("403");
        }
        if self.case == "a redirect" {
            return Response::builder()
                .status(307)
                .header("location", &self.destination)
                .body(complete(Bytes::new()))
                .map_err(io::Error::other);
        }
        response(200, &json!({"login": login, "id": 17, "type": "User"}))
    }

    /// Include the echo first so a premature conflict verdict fails the test.
    fn thread(&self) -> Value {
        let message = format!("Applied.\n\n<!-- vk-reply:{PREVIOUS} -->");
        if self.case == "an identical reply under another root" {
            return json!([comment(6001, LOGIN_A, Some(5000), &message)]);
        }
        json!([
            comment(6002, "mona", Some(5001), PREVIOUS),
            comment(6001, LOGIN_A, Some(5001), &message)
        ])
    }

    /// A dropped connection has no HTTP status or body for the caller to trust.
    fn post(&self, path: &str, body: &str, login: &'static str) -> io::Result<Reply> {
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
            "a stored write and a disconnect"
            | "a copied write and a disconnect"
            | "a disconnect without storage" => {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            "an acceptance that is not JSON" => return model::unreadable_acceptance(),
            _ => {}
        }
        let root = match path {
            ISSUE => None,
            INLINE => Some(5001),
            _ => return response(404, &json!({})),
        };
        let mut stored = comment(6001, login, root, body);
        stored = model::post_ownership(stored, &self.case);
        if let Some(url) = self.case.strip_prefix("recovery ")
            && let Some(fields) = stored.as_object_mut()
        {
            fields.insert("html_url".into(), json!(url));
            fields.remove("created_at");
        }
        response(201, &stored)
    }
}

/// Name the other synthetic account for copied-body and reconciliation cases.
fn other_login(login: &str) -> &'static str {
    if login == LOGIN_B { LOGIN_A } else { LOGIN_B }
}
