//! Step definitions for pooled credentials and their failure boundaries.

use std::cell::RefCell;

use rstest_bdd_macros::{StepArgs, given, then, when};
use serde_json::json;

use super::result_steps::{contract, redacted_login};
use super::{World, invoke, sandbox};

/// Captures shared by reply and preview steps.
#[derive(StepArgs)]
struct ReplyStep {
    /// Credential selector supplied in the feature.
    credential: String,
    /// Reference fragment supplied in the feature.
    fragment: String,
}

#[given("a two-account token pool with {case:string}")]
fn two_account_pool(world: &RefCell<World>, case: &str) {
    let mut scenario = world.borrow_mut();
    case.clone_into(&mut scenario.case);
    scenario.pool = sandbox::TokenPool::Two;
}

#[given("a single-entry token pool with {case:string}")]
fn single_entry_pool(world: &RefCell<World>, case: &str) {
    let mut scenario = world.borrow_mut();
    case.clone_into(&mut scenario.case);
    scenario.pool = sandbox::TokenPool::One;
}

#[when("I reply as {credential:string} to {fragment:string}")]
fn reply_as(world: &RefCell<World>, #[step_args] step: ReplyStep) -> std::io::Result<()> {
    world.borrow_mut().selector = Some(step.credential);
    invoke(world, &step.fragment, false)
}

#[when("I repeat the reply as {credential:string} to {fragment:string}")]
fn repeat_as(world: &RefCell<World>, #[step_args] step: ReplyStep) -> std::io::Result<()> {
    world.borrow_mut().selector = Some(step.credential);
    invoke(world, &step.fragment, true)
}

#[when("I preview as {credential:string} to {fragment:string}")]
fn preview_as(world: &RefCell<World>, #[step_args] step: ReplyStep) -> std::io::Result<()> {
    {
        let mut scenario = world.borrow_mut();
        scenario.selector = Some(step.credential);
        scenario.dry_run = true;
    }
    invoke(world, &step.fragment, false)
}

#[then("the preview names {login:string} without writing")]
fn preview_names(world: &RefCell<World>, login: &str) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert_eq!(result.code, 0, "a valid preview must succeed");
    assert_eq!(
        result.document.get("kind"),
        Some(&json!("vk.reply.preview")),
        "preview document kind"
    );
    assert_eq!(
        result.document.get("posting_login"),
        Some(&json!(login)),
        "preview must report the verified posting login"
    );
    assert!(
        result.document.get("reply").is_none(),
        "a preview must omit the reply field"
    );
    assert!(
        result
            .record
            .routes
            .iter()
            .all(|route| route.starts_with("GET ")),
        "preview must not send a write"
    );
    assert!(
        result
            .record
            .routes
            .iter()
            .any(|route| route == "GET /user"),
        "preview must authenticate first"
    );
    let redacted = redacted_login(&result.document, login);
    insta::allow_duplicates! {
        insta::assert_snapshot!(contract(&redacted, &[
            "/schema_version", "/kind", "/posting_login", "/tracking/placement",
            "/tracking/response_requested", "/requests/rest", "/exit_code"]), @r#"
        /schema_version = "1"
        /kind = "vk.reply.preview"
        /posting_login = "@LOGIN"
        /tracking/placement = "marker"
        /tracking/response_requested = false
        /requests/rest = 2
        /exit_code = 0
        "#);
    }
}

#[then("the requests were {routes:string}")]
fn requests(world: &RefCell<World>, routes: &str) {
    let expected = routes.split(", ").collect::<Vec<_>>();
    assert_eq!(
        world.borrow().result.record.routes,
        expected,
        "unexpected ordered request sequence"
    );
}

#[then("the reply author is {login:string}")]
fn reply_author(world: &RefCell<World>, login: &str) {
    assert_eq!(
        world.borrow().result.document.pointer("/reply/author"),
        Some(&json!(login)),
        "stored reply attribution must match the selected credential"
    );
}

#[then("only credential {label:string} was used")]
fn only_credential(world: &RefCell<World>, label: &str) {
    let result = &world.borrow().result;
    assert!(
        !result.record.routes.is_empty(),
        "expected at least one request"
    );
    assert_eq!(
        result.record.credentials.len(),
        result.record.routes.len(),
        "record one credential label per request"
    );
    assert!(
        result.record.credentials.iter().all(|seen| *seen == label),
        "unexpected credential labels {:?}",
        result.record.credentials
    );
}

#[then("no request was sent")]
fn no_request(world: &RefCell<World>) {
    let result = &world.borrow().result;
    assert!(
        result.record.routes.is_empty(),
        "expected no HTTP requests, saw {:?}",
        result.record.routes
    );
    assert!(
        result.record.credentials.is_empty(),
        "no credential may be sent"
    );
}
