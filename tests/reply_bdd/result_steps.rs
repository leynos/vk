//! Result and snapshot assertions for reply outcomes.

use std::cell::RefCell;

use rstest_bdd_macros::then;
use serde_json::{Value, json};

use super::{World, github};

/// Project only stable fields so snapshots never include identities, bodies or
/// credentials, even when an unrelated response field is accidentally added.
pub(super) fn contract(document: &Value, fields: &[&str]) -> String {
    fields
        .iter()
        .map(|pointer| {
            let value = document.pointer(pointer).unwrap_or(&Value::Null);
            format!("{pointer} = {value}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replace the verified preview login with a stable placeholder for snapshots.
pub(super) fn redacted_login(document: &Value, login: &str) -> Value {
    let mut redacted = document.clone();
    if let Some(field) = redacted.get_mut("posting_login") {
        let placeholder = if field.as_str() == Some(login) {
            "@LOGIN"
        } else {
            "@UNEXPECTED"
        };
        *field = json!(placeholder);
    }
    redacted
}

#[then("the preview contains the requested marker and no write")]
fn preview(world: &RefCell<World>) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert_eq!(result.code, 0, "a valid preview must succeed");
    assert_eq!(
        result.record.routes,
        ["GET /user", "GET /repos/acme/widgets/issues/comments/4002"],
        "preview reads the target without posting or searching for duplicates"
    );
    let document = &result.document;
    assert!(
        document.get("reply").is_none(),
        "a preview must omit the reply field"
    );
    assert_eq!(
        document.pointer("/tracking/id"),
        Some(&json!(github::PREVIOUS)),
        "preserve the supplied tracking ID"
    );
    let message = document
        .get("message")
        .and_then(Value::as_str)
        .expect("preview must include the message");
    assert!(
        message.ends_with(&format!("<!-- vk-reply:{} -->", github::PREVIOUS)),
        "place the supplied ID in the hidden marker"
    );
    assert_eq!(
        document.get("posting_login"),
        Some(&json!(github::LOGIN_A)),
        "preview must report the verified posting login"
    );
    let redacted = redacted_login(document, github::LOGIN_A);
    insta::assert_snapshot!(contract(&redacted, &["/schema_version", "/kind",
        "/posting_login", "/tracking/placement", "/tracking/response_requested",
        "/requests/rest", "/exit_code"]), @r#"
    /schema_version = "1"
    /kind = "vk.reply.preview"
    /posting_login = "@LOGIN"
    /tracking/placement = "marker"
    /tracking/response_requested = false
    /requests/rest = 2
    /exit_code = 0
    "#);
}

#[then("only the selected preferences affected the reply")]
fn preferences(world: &RefCell<World>) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert!(
        !result.redirected,
        "the selected origin and environment override must be ignored"
    );
    assert!(
        result.record.body.starts_with("@mona\n\nApplied."),
        "selected inline mention must be used"
    );
    let id = result
        .document
        .pointer("/tracking/id")
        .and_then(Value::as_str)
        .expect("tracking ID");
    assert!(
        result.record.body.ends_with(&format!("Tracking-ID: {id}")),
        "selected tracking must be visible"
    );
    insta::allow_duplicates! {
        insta::assert_snapshot!(contract(&result.document, &["/kind", "/tracking/placement",
            "/tracking/response_requested", "/reply/in_reply_to_id", "/verified", "/deduplicated"]), @r#"
        /kind = "vk.reply.result"
        /tracking/placement = "trailer"
        /tracking/response_requested = true
        /reply/in_reply_to_id = "5001"
        /verified = true
        /deduplicated = false
        "#);
    }
}

#[then("the last request fetched the referenced comment")]
fn target_read(world: &RefCell<World>) {
    assert_eq!(
        world.borrow().result.record.routes,
        ["GET /user", "GET /repos/acme/widgets/issues/comments/4002"],
        "verify the supplied number against the returned owner before any write"
    );
}

#[then("the missing target stopped the write without verification")]
fn missing(world: &RefCell<World>) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert_eq!(
        result.record.routes,
        [
            "GET /user",
            "GET /repos/acme/widgets/issues/comments/4002",
            "POST /repos/acme/widgets/issues/123/comments"
        ],
        "a 404 on the write must not trigger a read-back or reconciliation"
    );
    insta::assert_snapshot!(contract(&result.document, &["/kind", "/class", "/code", "/write_state", "/retryable", "/exit_code"]), @r#"
    /kind = "vk.reply.diagnostic"
    /class = "target_unavailable"
    /code = "target_gone"
    /write_state = "not_posted"
    /retryable = false
    /exit_code = 4
    "#);
}

#[then("the default file enabled JSON and an inline mention")]
fn default_file(world: &RefCell<World>) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert_eq!(
        result.document.get("kind"),
        Some(&json!("vk.reply.result")),
        "the default command table supplies JSON without an explicit selector"
    );
    assert!(
        result
            .record
            .body
            .starts_with("@mona\n\nApplied.\n\n<!-- vk-reply:"),
        "default preferences enable a mention without requesting a response"
    );
}
