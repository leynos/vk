//! End-to-end reply scenarios with isolated credentials and no live network.

use std::cell::RefCell;

use rstest::fixture;
use rstest_bdd_macros::{given, then, when};
use serde_json::{Value, json};

#[path = "reply_bdd/github.rs"]
mod github;
#[path = "reply_bdd/hostile.rs"]
mod hostile;
#[path = "reply_bdd/listing.rs"]
mod listing;
#[path = "reply_bdd/pool_steps.rs"]
mod pool_steps;
#[path = "reply_bdd/process.rs"]
mod process;
#[path = "reply_bdd/result_steps.rs"]
mod result_steps;
#[path = "reply_bdd/sandbox.rs"]
mod sandbox;
#[path = "reply_bdd/scenarios.rs"]
mod scenarios;
#[path = "reply_bdd/status.rs"]
mod status;

/// Each scenario owns its provider script and outcome.
#[derive(Default)]
struct World {
    /// Scenario precondition.
    case: String,
    /// Host credential layout.
    pool: sandbox::TokenPool,
    /// CLI credential selector supplied by the scenario.
    selector: Option<String>,
    /// Whether the command should preview without posting.
    dry_run: bool,
    /// Observed process and server behaviour.
    result: sandbox::Outcome,
}

#[fixture]
fn world() -> RefCell<World> {
    RefCell::default()
}

#[given("a conversation with {case:string}")]
fn conversation(world: &RefCell<World>, case: &str) {
    case.clone_into(&mut world.borrow_mut().case);
}

#[when("I reply to {fragment:string}")]
fn reply(world: &RefCell<World>, fragment: &str) -> std::io::Result<()> {
    invoke(world, fragment, false)
}

#[when("I repeat the reply to {fragment:string}")]
fn repeat(world: &RefCell<World>, fragment: &str) -> std::io::Result<()> {
    invoke(world, fragment, true)
}

/// Verify the common transport contract whatever the provider answered.
#[expect(
    clippy::panic_in_result_fn,
    reason = "Result propagates fixture errors while assertions identify contract failures"
)]
fn invoke(world: &RefCell<World>, fragment: &str, repeat: bool) -> std::io::Result<()> {
    let mut scenario = world.borrow_mut();
    let selector = scenario.selector.clone();
    let options = sandbox::Options {
        selector: selector.as_deref(),
        pool: scenario.pool,
        dry_run: scenario.dry_run,
    };
    let result = sandbox::run_with(&scenario.case, fragment, repeat, options)?;
    assert_eq!(
        result.record.bad_headers, 0,
        "every request must use a dedicated credential and pinned API version"
    );
    assert_eq!(
        result.record.credentials.len(),
        result.record.routes.len(),
        "record one credential label per request"
    );
    assert!(
        !result.record.credentials.contains(&"invalid"),
        "every request must use a configured credential"
    );
    assert_eq!(
        result.document.get("exit_code"),
        Some(&json!(result.code)),
        "the process and document must agree"
    );
    scenario.result = result;
    Ok(())
}

#[then("the command exits {code:i32} after {count:usize} write")]
fn single(world: &RefCell<World>, code: i32, count: usize) {
    outcome(world, code, count);
}

#[then("the command exits {code:i32} after {count:usize} writes")]
fn outcome(world: &RefCell<World>, code: i32, count: usize) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert_eq!(
        result.code, code,
        "wrong exit for {}: {}",
        scenario.case, result.document
    );
    let routes = &result.record.routes;
    let posts = routes
        .iter()
        .filter(|route| route.starts_with("POST "))
        .count();
    assert_eq!(posts, count, "wrong number of writes in {routes:?}");
    if code == 0 {
        assert_eq!(
            result.document.get("verified"),
            Some(&json!(true)),
            "success must be verified"
        );
        assert_eq!(
            result.document.pointer("/reply/comment_id"),
            Some(&json!("6001")),
            "return the public reply"
        );
        assert_eq!(
            result.document.pointer("/requests/rest"),
            Some(&json!(routes.len())),
            "report actual REST requests"
        );
    }
}

#[then("the reply asks the bot to quote its tracking ID")]
fn bot(world: &RefCell<World>) {
    let scenario = world.borrow();
    let result = &scenario.result;
    let id = result
        .document
        .pointer("/tracking/id")
        .and_then(Value::as_str)
        .expect("result tracking ID");
    assert!(uuid::Uuid::parse_str(id).is_ok(), "expected a UUID");
    assert!(
        result.record.body.starts_with(
            "@coderabbitai https://github.com/acme/widgets/pull/123#issuecomment-4001\n\nApplied."
        ),
        "the bot's mention and permalink precede the reply"
    );
    assert!(
        result.record.body.ends_with(&format!("Tracking-ID: {id}")),
        "the reported ID must appear in the trailer"
    );
    assert_eq!(
        result.record.routes,
        [
            "GET /user",
            "GET /repos/acme/widgets/issues/comments/4001",
            "POST /repos/acme/widgets/issues/123/comments",
            "GET /repos/acme/widgets/issues/comments/6001"
        ],
        "preflight, target, write and verification must occur in order"
    );
}

#[then("the person receives a mention and a hidden marker")]
fn person(world: &RefCell<World>) {
    let scenario = world.borrow();
    let result = &scenario.result;
    let id = result
        .document
        .pointer("/tracking/id")
        .and_then(Value::as_str)
        .expect("tracking ID");
    assert_eq!(
        result.record.body,
        format!(
            "@mona https://github.com/acme/widgets/pull/123#issuecomment-4002\n\nApplied.\n\n<!-- vk-reply:{id} -->"
        ),
        "a person receives no visible request"
    );
    assert_eq!(
        result.document.pointer("/tracking/response_requested"),
        Some(&json!(false)),
        "no response request"
    );
}

#[then("the reply is attached to root 5001")]
fn nested(world: &RefCell<World>) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert!(
        result
            .record
            .routes
            .contains(&format!("POST {}", github::INLINE)),
        "must reply to first comment"
    );
    assert!(
        result.record.body.starts_with("Applied.\n\n<!-- vk-reply:"),
        "inline messages need no mention"
    );
    assert_eq!(
        result.document.pointer("/reply/in_reply_to_id"),
        Some(&json!("5001")),
        "report the thread root"
    );
}

#[then("the diagnostic reports {code:string} and {state:string}")]
fn diagnostic(world: &RefCell<World>, code: &str, state: &str) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert_eq!(
        result.document.get("code"),
        Some(&json!(code)),
        "stable diagnostic code"
    );
    assert_eq!(
        result.document.get("write_state"),
        Some(&json!(state)),
        "safe recovery state"
    );
    if state != "not_posted" {
        assert_eq!(
            result.document.get("retryable"),
            Some(&json!(false)),
            "never suggest a blind retry"
        );
    }
    if code == "lifecycle_identity_unavailable" {
        assert!(
            result.record.routes.is_empty(),
            "a failed lookup forbids all API calls"
        );
    }
}

#[then("the retry delay is 60 seconds")]
fn delay(world: &RefCell<World>) {
    assert_eq!(
        world.borrow().result.document.get("retry_after_seconds"),
        Some(&json!(60)),
        "retain Retry-After"
    );
}

#[then("the discussion was checked for the uncertain write")]
fn reconcile(world: &RefCell<World>) {
    assert!(
        world
            .borrow()
            .result
            .record
            .routes
            .contains(&format!("GET {}", github::ISSUE)),
        "reconcile before deciding"
    );
}

#[then("the earlier reply was identified")]
fn duplicate(world: &RefCell<World>) {
    let scenario = world.borrow();
    assert_eq!(
        scenario.result.document.get("deduplicated"),
        Some(&json!(true)),
        "the original wins over an echo"
    );
    assert_eq!(
        scenario.result.document.pointer("/reply/author"),
        Some(&json!(github::LOGIN_A)),
        "deduplication must return the original author"
    );
}

#[then("the redirected origin was never contacted")]
fn redirect(world: &RefCell<World>) {
    let scenario = world.borrow();
    let result = &scenario.result;
    assert_eq!(
        result.record.routes,
        ["GET /user"],
        "redirect interrupts preflight"
    );
    assert_ne!(result.code, 0, "a redirect must fail closed");
    assert!(!result.redirected, "no connection may reach the new origin");
}
