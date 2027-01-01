//! GitHub fixture response bodies and scripted failures.

use std::io;

use hyper::body::Bytes;
use serde_json::{Value, json};

use super::{LOGIN_A, Reply, complete, partial, response};

/// A stable numeric identifier for each fixture login.
fn author_id(login: &str) -> u64 {
    if login == LOGIN_A { 17 } else { 19 }
}

/// A GitHub comment has an API owner URL and a separate public permalink.
pub(super) fn comment(id: u64, login: &str, root: Option<u64>, body: &str) -> Value {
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
        "user": {"login": login, "type": kind, "id": author_id(login)},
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
pub(super) fn scripted_failure(script: &str) -> io::Result<Reply> {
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

/// Acknowledge the write with a complete body that no JSON parser accepts.
pub(super) fn unreadable_acceptance() -> io::Result<Reply> {
    http::Response::builder()
        .status(201)
        .header("content-type", "application/json")
        .body(complete(Bytes::from_static(b"<html>Created</html>")))
        .map_err(io::Error::other)
}

/// Vary the API owner alone or move both ownership fields together.
pub(super) fn post_ownership(mut stored: Value, scenario: &str) -> Value {
    let Some(fields) = stored.as_object_mut() else {
        return stored;
    };
    if matches!(scenario, "another pull" | "inconsistent owner") {
        fields.insert(
            "issue_url".into(),
            json!("https://api.github.com/repos/acme/widgets/issues/124"),
        );
    }
    if scenario == "another pull" {
        fields.insert(
            "html_url".into(),
            json!("https://github.com/acme/widgets/pull/124#issuecomment-6001"),
        );
    }
    stored
}
