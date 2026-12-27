//! Observe the actual command, its transcript and every received operation.

#[path = "command_bdd/operations.rs"]
mod operations;
use assert_cmd::prelude::*;
use rstest::fixture;
use rstest_bdd_macros::{given, scenario, then, when};
use serde_json::Value;
use std::cell::RefCell;
use std::process::{Command, Output, Stdio};
use vk_test_support::scripted_http::ScriptedServer;
#[path = "command_bdd/script.rs"]
mod script;
use script::script;

#[derive(Default)]
struct Contract {
    command: String,
    case: String,
    result: Option<Output>,
    requests: Vec<Value>,
    records: Vec<Value>,
}

#[fixture]
fn contract() -> RefCell<Contract> {
    RefCell::default()
}

#[given("the {command:string} command with a {kind:string} case")]
fn select(contract: &RefCell<Contract>, command: &str, kind: &str) {
    let mut world = contract.borrow_mut();
    world.command = command.to_owned();
    world.case = kind.to_owned();
}

#[path = "command_bdd/cases.rs"]
mod cases;
use cases::reference;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[when("the client runs against the scripted endpoint")]
fn exercise(contract: &RefCell<Contract>) -> TestResult {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let mut world = contract.borrow_mut();
    let server =
        runtime.block_on(async { ScriptedServer::start(script(&world.command, &world.case)) })?;
    let sandbox = tempfile::tempdir()?;
    let transcript = sandbox.path().join("request.jsonl");
    let mut cmd = Command::cargo_bin("vk")?;
    cmd.env_clear()
        .current_dir(sandbox.path())
        .env("HOME", sandbox.path())
        .env("XDG_CONFIG_HOME", sandbox.path())
        .env("GITHUB_TOKEN", "synthetic")
        .env("LANG", "C.UTF-8")
        .env("NO_COLOR", "1")
        .env("GITHUB_GRAPHQL_URL", server.url())
        .env("GITHUB_API_URL", server.url())
        .arg("--transcript")
        .arg(&transcript)
        .arg(&world.command)
        .arg(reference(&world.command, &world.case));
    if world.case == "output" {
        // A read-only descriptor fails writes even on hosts without /dev/full.
        let file = tempfile::NamedTempFile::new_in(sandbox.path())?;
        let readonly = cap_std::fs::File::open_ambient(file.path(), cap_std::ambient_authority())?;
        cmd.stdout(Stdio::from(readonly.into_std()));
    }
    let output = cmd.output();
    world.requests = server.requests();
    assert_eq!(
        world.requests.len(),
        server.hits(),
        "all requests must contain GraphQL JSON"
    );
    runtime.block_on(server.shutdown());
    world.result = Some(output?);
    if transcript.try_exists()? {
        let dir = cap_std::fs::Dir::open_ambient_dir(sandbox.path(), cap_std::ambient_authority())?;
        world.records = dir
            .read_to_string("request.jsonl")?
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
    }
    Ok(())
}

/// Identify the diagnostic that distinguishes each unsuccessful scenario.
fn failure_detail(command: &str, case: &str) -> &'static str {
    match (command, case) {
        ("pr", "omitted_nodes" | "omitted_comment_list") => "missing field `nodes`",
        (
            "pr",
            "null_nodes"
            | "null_entry"
            | "null_comment_list"
            | "null_comment_entry"
            | "paged_null_comment_list",
        ) => "incomplete review nodes",
        (
            _,
            "omitted_nodes"
            | "null_nodes"
            | "null_entry"
            | "null_comment_list"
            | "omitted_comment_list"
            | "null_comment_entry"
            | "null_comment_id",
        ) => "incomplete discussion search",
        (_, "api") => "fixture rejected the operation",
        (_, "forbidden") => "403",
        (_, "unknown") => "404",
        (_, "mutation") => "503",
        (_, "missing") => "comment 1 not found",
        (_, "absent") => "issue #1 not found",
        (_, "http") => "401",
        (_, "output") => "io error",
        _ => "invalid",
    }
}

/// A silent resolve remains successful when only stdout cannot be written.
fn is_success(world: &Contract) -> bool {
    matches!(
        (world.case.as_str(), world.command.as_str()),
        ("success" | "empty", _) | ("output", "resolve")
    )
}

/// Return the exit code expected for a command scenario.
fn expected_exit(world: &Contract) -> i32 {
    if is_success(world) {
        0
    } else if world.case == "invalid" {
        2
    } else if matches!(world.case.as_str(), "missing" | "absent") {
        3
    } else {
        1
    }
}

/// Check each recorded operation against the matching wire request.
fn check_transcript(world: &Contract) {
    assert_eq!(
        world.records.len(),
        world.requests.len(),
        "record each successful operation"
    );
    for (record, request) in world.records.iter().zip(&world.requests) {
        assert_eq!(
            record.get("request"),
            Some(request),
            "transcript must capture the actual operation"
        );
        assert_eq!(
            record.get("status").and_then(Value::as_u64),
            Some(200),
            "successful response status"
        );
    }
}

/// A visible PR comment and the empty-state message are mutually exclusive.
fn check_success_output(world: &Contract, stdout: &str) {
    let valid = match (world.command.as_str(), world.case.as_str()) {
        ("resolve", _) => stdout.is_empty(),
        ("issue", _) => stdout.contains("Proof title") && stdout.contains("Proof body"),
        ("pr", "success") => {
            stdout.contains("Please check the retry interval")
                && !stdout.contains("No unresolved comments.")
        }
        ("pr", "empty") => {
            stdout.contains("No unresolved comments.")
                && !stdout.contains("Please check the retry interval")
        }
        _ => false,
    };
    assert!(
        valid,
        "unexpected output for {} {}: {stdout:?}",
        world.command, world.case
    );
}

#[then("the command result matches the case")]
fn check_result(contract: &RefCell<Contract>) -> TestResult {
    let world = contract.borrow();
    let output = world.result.as_ref().ok_or("command did not run")?;
    let stdout = std::str::from_utf8(&output.stdout)?;
    let stderr = std::str::from_utf8(&output.stderr)?;
    let success = is_success(&world);
    assert_eq!(
        output.status.code(),
        Some(expected_exit(&world)),
        "unexpected result {output:?}"
    );
    if success {
        assert!(stderr.is_empty(), "success emitted {stderr}");
        check_transcript(&world);
        check_success_output(&world, stdout);
    } else {
        assert!(
            stdout.is_empty(),
            "failure leaked partial output {stdout:?}"
        );
        if world.case == "invalid" {
            assert_eq!(
                stderr, "Error: invalid reference\n",
                "each command keeps the stable invalid-reference diagnostic"
            );
        }
        let detail = failure_detail(&world.command, &world.case);
        assert!(stderr.contains(detail), "expected {detail} in {stderr:?}");
        if matches!(
            world.case.as_str(),
            "null_nodes"
                | "null_entry"
                | "omitted_nodes"
                | "null_comment_list"
                | "omitted_comment_list"
                | "null_comment_entry"
                | "null_comment_id"
                | "paged_null_comment_list"
        ) {
            assert!(
                !stderr.contains("not found"),
                "incomplete search cannot confirm absence: {stderr:?}"
            );
        }
    }
    Ok(())
}

#[then("the endpoint received {count:int} operations")]
fn check_count(contract: &RefCell<Contract>, count: usize) {
    let world = contract.borrow();
    assert_eq!(
        world.requests.len(),
        count,
        "unexpected operations {:?}",
        world.requests
    );
    operations::check(&world.command, &world.requests);
}
// Scenario bindings

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr records a successful operation"
)]
fn pr_success(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr reports no unresolved threads"
)]
fn pr_empty(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr reports a GraphQL rejection"
)]
fn pr_api(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr does not retry an HTTP rejection"
)]
fn pr_http(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr rejects an invalid reference locally"
)]
fn pr_invalid(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr runs with an unwritable output stream"
)]
fn pr_output(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/issue.feature",
    name = "issue records a successful operation"
)]
fn issue_success(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/issue.feature",
    name = "issue reports a GraphQL rejection"
)]
fn issue_api(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/issue.feature",
    name = "issue does not retry an HTTP rejection"
)]
fn issue_http(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/issue.feature",
    name = "issue rejects an invalid reference locally"
)]
fn issue_invalid(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/issue.feature",
    name = "issue runs with an unwritable output stream"
)]
fn issue_output(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve records a successful operation"
)]
fn resolve_success(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve reports a GraphQL rejection"
)]
fn resolve_api(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve does not retry an HTTP rejection"
)]
fn resolve_http(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve rejects an invalid reference locally"
)]
fn resolve_invalid(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve runs with an unwritable output stream"
)]
fn resolve_output(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr does not retry forbidden reads"
)]
fn pr_forbidden(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/issue.feature",
    name = "issue does not retry an HTTP 404"
)]
fn issue_unknown(contract: RefCell<Contract>) {
    drop(contract);
}

#[path = "command_bdd/scenarios.rs"]
mod scenarios;
