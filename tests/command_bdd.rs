//! Observe the actual command, its transcript and every received operation.

use assert_cmd::prelude::*;
use rstest::fixture;
use rstest_bdd_macros::{given, scenario, then, when};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::process::{Command, Output, Stdio};
use vk_test_support::scripted_http::{ScriptedReply, ScriptedServer};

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

fn script(command: &str, kind: &str) -> Vec<ScriptedReply> {
    let page = json!({"endCursor":null,"hasNextPage":false});
    let comments = json!({"nodes":[{"fullDatabaseId":"1"}],"pageInfo":page});
    let nodes = if command == "resolve" {
        json!([{"id":"t","comments":comments}])
    } else {
        json!([])
    };
    let nodes = if kind == "missing" { json!([]) } else { nodes };
    let threads = json!({"nodes":nodes, "pageInfo":page});
    let repo = json!({"pullRequest":{"reviewThreads":threads},"issue":{"title":"Proof title","body":"Proof body"}});
    match kind {
        "absent" => vec![ScriptedReply::json(
            200,
            r#"{"data":{"repository":{"issue":null}}}"#,
        )],
        "forbidden" => vec![ScriptedReply::json(403, r#"{"message":"Forbidden"}"#)],
        "unknown" => vec![ScriptedReply::json(404, r#"{"message":"Missing"}"#)],
        "mutation" => vec![
            ScriptedReply::json(200, json!({"data":{"repository":repo}}).to_string()),
            ScriptedReply::json(503, r#"{"message":"Unavailable"}"#),
        ],
        "api" => vec![ScriptedReply::json(
            200,
            r#"{"errors":[{"message":"rejected"}]}"#,
        )],
        "http" => vec![ScriptedReply::json(401, r#"{"message":"Unauthorized"}"#)],
        _ => vec![
            ScriptedReply::json(200, json!({"data":{"repository":repo}}).to_string()),
            ScriptedReply::json(
                200,
                r#"{"data":{"resolveReviewThread":{"clientMutationId":null}}}"#,
            ),
        ],
    }
}

fn reference(command: &str, kind: &str) -> &'static str {
    if kind == "invalid" {
        return "not-a-reference";
    }
    if kind == "missing" {
        return "https://github.com/o/r/pull/83#discussion_r1";
    }
    match command {
        "pr" => "https://github.com/o/r/pull/83",
        "issue" => "https://github.com/o/r/issues/1",
        _ => "https://github.com/o/r/pull/83#discussion_r1",
    }
}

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

#[then("the command result matches the case")]
fn check_result(contract: &RefCell<Contract>) -> TestResult {
    let world = contract.borrow();
    let output = world.result.as_ref().ok_or("command did not run")?;
    let stdout = std::str::from_utf8(&output.stdout)?;
    let stderr = std::str::from_utf8(&output.stderr)?;
    let silent = world.command == "resolve";
    let success = world.case == "success" || (world.case == "output" && silent);
    assert_eq!(
        output.status.code(),
        Some(if success {
            0
        } else if world.case == "invalid" {
            2
        } else if matches!(world.case.as_str(), "missing" | "absent") {
            3
        } else {
            1
        }),
        "unexpected result {output:?}"
    );
    if success {
        assert!(stderr.is_empty(), "success emitted {stderr}");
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
        let expected = if world.command == "issue" {
            "Proof title"
        } else {
            "No unresolved comments."
        };
        assert!(
            if silent {
                stdout.is_empty()
            } else {
                stdout.contains(expected)
            },
            "unexpected output {stdout:?}"
        );
    } else {
        assert!(
            stdout.is_empty(),
            "failure leaked partial output {stdout:?}"
        );
        let detail = match world.case.as_str() {
            "api" => "rejected",
            "forbidden" => "403",
            "unknown" => "404",
            "mutation" => "503",
            "missing" => "comment 1 not found",
            "absent" => "issue #1 not found",
            "http" => "401",
            "output" => "io error",
            _ => "invalid",
        };
        assert!(stderr.contains(detail), "expected {detail} in {stderr:?}");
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

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve does not replay a failed mutation"
)]
fn resolve_mutation(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr distinguishes an absent discussion"
)]
fn pr_missing(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve does not mutate an absent discussion"
)]
fn resolve_missing(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/issue.feature",
    name = "issue distinguishes a missing target from an HTTP failure"
)]
fn issue_absent(contract: RefCell<Contract>) {
    drop(contract);
}
