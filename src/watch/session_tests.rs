//! Tests for a whole observation session over fakes.
//!
//! These exercise authentication, polling, verification, and both output
//! framings together, with a fake clock so that timestamps and pacing are
//! exact. The documents written to stdout are snapshotted because they are
//! the contract other programs parse.

use std::future::{Future, pending};
use std::io::Write;
use std::path::PathBuf;
use std::pin::pin;
use std::time::Duration;

use rstest::rstest;
use serde_json::{Value, json};

use super::Startup;
use crate::cli_args::{TransportPolicy, WatchArgs};
use crate::watch::api::{ApiOrigin, RequestCounts};
use crate::watch::auth::AuthError;
use crate::watch::auth::fake::FakeProvider;
use crate::watch::budget::fake::{FakeCapability, OpenBudget};
use crate::watch::budget::{Budget, Reserves};
use crate::watch::clock::fake::FakeClock;
use crate::watch::diagnostic::{Diagnostic, DiagnosticClass};
use crate::watch::host_config::HostConfig;
use crate::watch::http::fake::FakeHttp;
use crate::watch::output::human::Style;
use crate::watch::plan::{OutputMode, WatchPlan};
use crate::watch::snapshot::fixtures::{HEAD, OTHER, check_run, page};

#[path = "session_tests/budget.rs"]
mod budget;
#[path = "session_tests/delivery.rs"]
mod delivery;
#[path = "session_tests/run_target.rs"]
mod run_target;
#[path = "session_tests/source.rs"]
mod source;
#[path = "session_tests/stream.rs"]
mod stream;
#[path = "session_tests/transport.rs"]
mod transport;

/// Pull request every session observes.
const PR_URL: &str = "https://github.com/octo/widgets/pull/7";

/// Build a plan for `PR_URL` after applying `adjust` to the arguments.
///
/// The plan polls unless `adjust` says otherwise, so that a test scripts
/// only reads; the event stream has tests of its own.
fn plan(adjust: impl FnOnce(&mut WatchArgs)) -> WatchPlan {
    let mut args = WatchArgs {
        target: PR_URL.to_owned(),
        transport: Some(TransportPolicy::Poll),
        ..WatchArgs::default()
    };
    adjust(&mut args);
    WatchPlan::from_args(&args, false).expect("test arguments are valid")
}

/// Host settings with the default polling interval.
fn host() -> HostConfig {
    HostConfig {
        app_id: "6169914".to_owned(),
        private_key_path: PathBuf::new(),
        api_origin: ApiOrigin::github(),
        poll_min: Duration::from_secs(60),
        poll_max: Duration::from_secs(120),
        reserves: Reserves {
            rest: 1500,
            graphql: 1500,
        },
    }
}

/// A page with one check in the given status.
fn one_check(status: &str, conclusion: Option<&str>) -> Value {
    page(
        HEAD,
        HEAD,
        &json!([check_run("build", status, conclusion)]),
        None,
    )
}

/// What a session produced.
struct Ran {
    /// Exit code of a completed observation, or the diagnostic.
    result: Result<u8, Diagnostic>,
    /// Everything written to stdout.
    stdout: String,
    /// Tokens requested from the provider.
    token_requests: u32,
}

/// A session's collaborators, other than the transport and the plan.
struct Wiring<'a, F> {
    /// Source of installation tokens.
    provider: &'a FakeProvider,
    /// Shared request budget.
    budget: &'a dyn Budget,
    /// Output framing.
    mode: OutputMode,
    /// Resolves when the caller cancels.
    cancel: F,
}

/// Run a session against `http`, writing to `stdout`.
async fn run_with<F: Future<Output = ()>>(
    http: &FakeHttp,
    plan: &WatchPlan,
    wiring: Wiring<'_, F>,
    stdout: &mut dyn Write,
) -> Result<u8, Diagnostic> {
    let host = host();
    let clock = FakeClock::new();
    let counts = RequestCounts::default();
    let capability = FakeCapability::default();
    let session = Startup {
        plan,
        host: &host,
        sources: crate::watch::entry::sources::Sources {
            http,
            host: &host,
            counts: &counts,
            budget: wiring.budget,
        },
        clock: &clock,
        provider: wiring.provider,
        capability: &capability,
        mode: wiring.mode,
        style: Style::decorated(false),
    };
    session.run(pin!(wiring.cancel), stdout).await
}

/// Run an uncancelled session to completion against `http`.
async fn run(http: &FakeHttp, provider: FakeProvider, plan: &WatchPlan, mode: OutputMode) -> Ran {
    let mut stdout = Vec::new();
    let budget = OpenBudget::default();
    let wiring = Wiring {
        provider: &provider,
        budget: &budget,
        mode,
        cancel: pending(),
    };
    let result = run_with(http, plan, wiring, &mut stdout).await;
    Ran {
        result,
        stdout: String::from_utf8(stdout).expect("output is UTF-8"),
        token_requests: provider.calls.get(),
    }
}

/// Parse stdout as exactly one JSON document followed by a newline.
fn single_document(stdout: &str) -> Value {
    let body = stdout.strip_suffix('\n');
    assert!(
        body.is_some_and(|document| !document.contains('\n')),
        "stdout must hold one document followed by its newline: {stdout:?}"
    );
    serde_json::from_str(body.unwrap_or(stdout)).expect("stdout is one JSON document")
}

/// Render a document for snapshotting.
fn pretty(document: &Value) -> String {
    serde_json::to_string_pretty(document).expect("document renders")
}

#[tokio::test]
async fn a_passing_pull_request_yields_one_result_document() {
    let http = FakeHttp::default();
    http.reply(200, &one_check("IN_PROGRESS", None))
        .reply(200, &one_check("COMPLETED", Some("SUCCESS")))
        .reply(200, &one_check("COMPLETED", Some("SUCCESS")));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan(|_| {}),
        OutputMode::Json,
    )
    .await;

    assert_eq!(ran.result, Ok(0), "a satisfied verdict exits with 0");
    let document = single_document(&ran.stdout);
    assert_eq!(
        document.get("verdict"),
        Some(&json!("satisfied")),
        "the verdict is explicit"
    );
    assert_eq!(
        document.pointer("/requests/graphql"),
        Some(&json!(3)),
        "the pending read, the terminal read, and the verification are all counted"
    );
    insta::assert_snapshot!("session_result_satisfied", pretty(&document));
}

#[tokio::test]
async fn failed_checks_are_a_completed_observation_with_exit_code_one() {
    let http = FakeHttp::default();
    let nodes = json!([
        check_run("build", "COMPLETED", Some("SUCCESS")),
        check_run("lint", "COMPLETED", Some("FAILURE")),
        check_run("test", "COMPLETED", Some("TIMED_OUT")),
    ]);
    http.reply(200, &page(HEAD, HEAD, &nodes, None))
        .reply(200, &page(HEAD, HEAD, &nodes, None));
    let plan = plan(|args| args.limit = Some(2));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Json,
    )
    .await;

    assert_eq!(ran.result, Ok(1), "a failed verdict exits with 1");
    let document = single_document(&ran.stdout);
    assert_eq!(
        document.get("exit_code"),
        Some(&json!(1)),
        "a valid result document is not a passing verdict"
    );
    assert_eq!(
        document.pointer("/counts/failed"),
        Some(&json!(2)),
        "counts describe the whole collection, not the displayed items"
    );
    assert_eq!(
        document.pointer("/check_items/truncated"),
        Some(&json!(true)),
        "a bounded projection says when it omits checks"
    );
    insta::assert_snapshot!("session_result_failed", pretty(&document));
}

#[tokio::test]
async fn the_human_transcript_tells_the_same_story() {
    let http = FakeHttp::default();
    let failing = json!([
        check_run("build", "COMPLETED", Some("SUCCESS")),
        check_run("lint", "COMPLETED", Some("FAILURE")),
    ]);
    http.reply(200, &one_check("QUEUED", None))
        .reply(200, &page(HEAD, HEAD, &failing, None))
        .reply(200, &page(HEAD, HEAD, &failing, None));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan(|_| {}),
        OutputMode::Human,
    )
    .await;

    assert_eq!(
        ran.result,
        Ok(1),
        "the exit code does not depend on the framing"
    );
    insta::assert_snapshot!("session_human_failed", ran.stdout);
}

#[rstest]
#[case::not_installed(
    AuthError::NotInstalled { owner: "octo".to_owned(), repo: "widgets".to_owned() },
    "app_not_installed",
    false
)]
#[case::rejected(AuthError::AppRejected, "app_rejected", false)]
#[case::unreachable(AuthError::Unavailable, "github_unavailable", true)]
#[tokio::test]
async fn an_authentication_failure_reads_nothing(
    #[case] error: AuthError,
    #[case] code: &str,
    #[case] is_retryable: bool,
) {
    let http = FakeHttp::default();

    let ran = run(
        &http,
        FakeProvider::failing(error),
        &plan(|_| {}),
        OutputMode::Json,
    )
    .await;

    let diagnostic = ran.result.expect_err("authentication fails");
    assert_eq!(
        (diagnostic.class, diagnostic.code, diagnostic.retryable),
        (DiagnosticClass::Authentication, code, is_retryable),
        "unexpected diagnostic: {diagnostic:?}"
    );
    assert!(
        ran.stdout.is_empty(),
        "a failure writes nothing to stdout: {:?}",
        ran.stdout
    );
    assert!(http.sent().is_empty(), "nothing is read without a token");
}

#[tokio::test]
async fn a_passing_head_that_is_not_the_expected_one_is_superseded() {
    let http = FakeHttp::default();
    http.reply(200, &one_check("COMPLETED", Some("SUCCESS")));
    let plan = plan(|args| args.expect_head = Some(OTHER.to_owned()));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Json,
    )
    .await;

    let diagnostic = ran.result.expect_err("the head is not the expected one");
    assert_eq!(
        (diagnostic.class.exit_code(), diagnostic.code),
        (4, "head_superseded"),
        "unexpected diagnostic: {diagnostic:?}"
    );
    assert!(
        ran.stdout.is_empty(),
        "no result document for a superseded head"
    );
}

#[tokio::test]
async fn the_deadline_reports_the_last_observation() {
    let http = FakeHttp::default();
    for _ in 0..4 {
        http.reply(200, &one_check("IN_PROGRESS", None));
    }
    let plan = plan(|args| args.timeout = Some("90s".to_owned()));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Json,
    )
    .await;

    let diagnostic = ran.result.expect_err("the deadline expires");
    assert_eq!(diagnostic.class.exit_code(), 8, "timeout exit code");
    let last = diagnostic
        .last_observation
        .expect("a timeout carries the last observation");
    assert_eq!(
        (last.blocking, last.head_sha.as_deref()),
        ("checks_pending", Some(HEAD)),
        "the blocking reason and revision are reported"
    );
    assert_eq!(
        http.sent().len(),
        2,
        "reads at 0 s and 60 s, none after the deadline"
    );
}
