//! E2E tests for handling outdated review threads.
//!
//! Each case runs the binary against the local MITM server and asserts the
//! rendered stdout. Cases can add a selected configuration file, environment
//! values, and CLI arguments to exercise precedence at the executable boundary.

use assert_cmd::prelude::*;
use http_body_util::Full;
use hyper::{Response, StatusCode};
use predicates::{prelude::*, str::contains};
use rstest::rstest;
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::task;

#[path = "support/capfs.rs"]
mod capfs;
#[path = "utils/sequential.rs"]
mod sequential;
mod utils;
use sequential::set_sequential_responder;
use utils::start_mitm;

const PR_URL: &str = "https://github.com/o/r/pull/1";
const THREADS_BODY: &str = include_str!("fixtures/review_threads_outdated.json");
const MULTI_FILE_THREADS_BODY: &str =
    include_str!("fixtures/review_threads_outdated_multiple_files.json");

/// How a test passes an explicit selector to the binary.
#[derive(Clone, Copy)]
enum Selector {
    /// `VK_CONFIG_PATH` in the child environment.
    Environment,
    /// `--config-path PATH` on the command line.
    Cli,
    /// `--config-path=PATH` on the command line.
    CliJoined,
}

/// One executable-boundary PR output case.
struct PrCase {
    /// Optional selected configuration content and selector spelling.
    config: Option<(&'static str, Selector)>,
    /// Environment values applied after isolation.
    env: &'static [(&'static str, &'static str)],
    /// CLI arguments after the binary name.
    args: &'static [&'static str],
    /// Review-thread response fixture.
    threads: &'static str,
    /// Text the rendered output must contain.
    expected_stdout: &'static str,
    /// Text the rendered output must not contain.
    unexpected_stdout: Option<&'static str>,
}

/// Build an isolated `vk` command pointed at the MITM server.
fn isolated_vk_cmd(addr: SocketAddr) -> Command {
    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear()
        .env("GITHUB_GRAPHQL_URL", format!("http://{addr}/graphql"))
        .env("GITHUB_API_URL", format!("http://{addr}"))
        .env("GITHUB_TOKEN", "dummy")
        .env("NO_COLOR", "1")
        .env("CLICOLOR_FORCE", "0");
    cmd
}

/// Apply a selected configuration file to `cmd`.
fn apply_selected(cmd: &mut Command, dir: &Path, content: &str, selector: Selector) {
    let path = dir.join("selected.toml");
    capfs::write_file(&path, content).expect("write selected config");
    match selector {
        Selector::Environment => {
            cmd.env("VK_CONFIG_PATH", &path);
        }
        Selector::Cli => {
            cmd.arg("--config-path").arg(&path);
        }
        Selector::CliJoined => {
            let mut argument = std::ffi::OsString::from("--config-path=");
            argument.push(path.as_os_str());
            cmd.arg(argument);
        }
    }
}

/// Run one case against a fresh server and configuration sandbox.
async fn run_pr_case(case: PrCase) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let threads_body = case.threads.to_string();
    let reviews_body = include_str!("fixtures/reviews_empty.json").to_string();
    set_sequential_responder(&handler, vec![threads_body, reviews_body]);

    task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create config sandbox");
        let mut cmd = isolated_vk_cmd(addr);
        cmd.env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env("XDG_CONFIG_DIRS", dir.path())
            .current_dir(dir.path());
        if let Some((content, selector)) = case.config {
            apply_selected(&mut cmd, dir.path(), content, selector);
        }
        for (key, value) in case.env {
            cmd.env(key, value);
        }

        let assert = cmd
            .args(case.args)
            .assert()
            .success()
            .stdout(contains(case.expected_stdout));
        let assert = match case.unexpected_stdout {
            Some(text) => assert.stdout(contains(text).not()),
            None => assert,
        };
        assert.stderr(predicates::str::is_empty());
    })
    .await
    .expect("spawn blocking");

    shutdown.shutdown().await;
}

/// Run one case on a current-thread runtime.
fn run_case(case: PrCase) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build test runtime")
        .block_on(run_pr_case(case));
}

#[rstest]
#[case::default_hides_outdated(PrCase {
    config: None,
    env: &[],
    args: &["pr", PR_URL],
    threads: THREADS_BODY,
    expected_stdout: "No unresolved comments.",
    unexpected_stdout: Some("obsolete"),
})]
#[case::flag_shows_outdated(PrCase {
    config: None,
    env: &[],
    args: &["pr", PR_URL, "-o"],
    threads: THREADS_BODY,
    expected_stdout: "obsolete",
    unexpected_stdout: None,
})]
#[case::file_filter_limits_outdated(PrCase {
    config: None,
    env: &[],
    args: &["pr", PR_URL, "-o", "file.rs"],
    threads: MULTI_FILE_THREADS_BODY,
    expected_stdout: "obsolete",
    unexpected_stdout: Some("current"),
})]
fn pr_outdated_output_cases(#[case] case: PrCase) {
    run_case(case);
}

#[rstest]
#[case::environment_selector(PrCase {
    config: Some(("[cmds.pr]\nshow_outdated = true\n", Selector::Environment)),
    env: &[],
    args: &["pr", PR_URL],
    threads: THREADS_BODY,
    expected_stdout: "obsolete",
    unexpected_stdout: None,
})]
#[case::separate_cli_selector(PrCase {
    config: Some(("[cmds.pr]\nshow_outdated = true\n", Selector::Cli)),
    env: &[],
    args: &["pr", PR_URL],
    threads: THREADS_BODY,
    expected_stdout: "obsolete",
    unexpected_stdout: None,
})]
#[case::joined_cli_selector(PrCase {
    config: Some(("[cmds.pr]\nshow_outdated = true\n", Selector::CliJoined)),
    env: &[],
    args: &["pr", PR_URL],
    threads: THREADS_BODY,
    expected_stdout: "obsolete",
    unexpected_stdout: None,
})]
#[case::environment_overrides_file(PrCase {
    config: Some(("[cmds.pr]\nshow_outdated = true\n", Selector::Environment)),
    env: &[("VK_CMDS_PR_SHOW_OUTDATED", "false")],
    args: &["pr", PR_URL],
    threads: THREADS_BODY,
    expected_stdout: "No unresolved comments.",
    unexpected_stdout: Some("obsolete"),
})]
#[case::cli_overrides_file(PrCase {
    config: Some(("[cmds.pr]\nshow_outdated = false\n", Selector::Cli)),
    env: &[],
    args: &["pr", PR_URL, "-o"],
    threads: THREADS_BODY,
    expected_stdout: "obsolete",
    unexpected_stdout: None,
})]
#[case::selected_reference(PrCase {
    config: Some(("[cmds.pr]\nreference = \"1\"\n", Selector::Environment)),
    env: &[],
    args: &["--repo", "o/r", "pr"],
    threads: THREADS_BODY,
    expected_stdout: "No unresolved comments.",
    unexpected_stdout: Some("obsolete"),
})]
fn selected_file_output_cases(#[case] case: PrCase) {
    run_case(case);
}

/// The command must explain that it ignored data even for specialised errors.
#[rstest]
#[case::missing("NOT_FOUND", "pull request #1 not found")]
#[case::limited("RATE_LIMITED", "rate limit")]
#[tokio::test]
async fn partial_response_diagnostics(#[case] kind: &str, #[case] expected: &str) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let response = serde_json::json!({
        "data": {"repository": {"pullRequest": null}},
        "errors": [{"type":kind,"path":["repository","pullRequest"],"message":"unavailable"}]
    });
    set_sequential_responder(&handler, vec![response.to_string(); 6]);
    let output = task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create config sandbox");
        isolated_vk_cmd(addr)
            .env("HOME", dir.path())
            .current_dir(dir.path())
            .args(["pr", PR_URL])
            .output()
            .expect("run the PR command")
    })
    .await
    .expect("join the command worker");
    shutdown.shutdown().await;
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "partial data must fail the command"
    );
    assert!(
        diagnostic.contains(expected),
        "lost the original error: {diagnostic}"
    );
    assert!(
        diagnostic.contains("partial data discarded"),
        "missing partial data notice: {diagnostic}"
    );
}

#[tokio::test]
async fn retry_trace_omits_discarded_rate_limit_data() {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let requests = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&requests);
    *handler.lock().expect("configure responder") = Box::new(move |_request| {
        let first = hits.fetch_add(1, Ordering::SeqCst) == 0;
        let body = if first {
            serde_json::json!({
                "data": {"private": "secret-retry-log-marker"},
                "errors": [{"type": "RATE_LIMITED", "message": "wait briefly"}]
            })
            .to_string()
        } else {
            "{}".to_owned()
        };
        Response::builder()
            .status(if first {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::BAD_REQUEST
            })
            .header("retry-after", "0")
            .header("Content-Type", "application/json")
            .body(Full::from(body))
            .expect("valid scripted response")
    });
    let output = task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create config sandbox");
        isolated_vk_cmd(addr)
            .env("RUST_LOG", "warn")
            .env("HOME", dir.path())
            .current_dir(dir.path())
            .args(["pr", PR_URL])
            .output()
            .expect("run the PR command")
    })
    .await
    .expect("join the command worker");
    shutdown.shutdown().await;
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        requests.load(Ordering::SeqCst) >= 2,
        "rate limit must trigger a retry"
    );
    assert!(
        diagnostic.contains("retrying GraphQL query"),
        "retry trace must be captured: {diagnostic}"
    );
    assert!(
        diagnostic.contains("partial data discarded"),
        "retry trace must announce discarded data: {diagnostic}"
    );
    assert!(
        !diagnostic.contains("secret-retry-log-marker"),
        "retry trace must omit partial data: {diagnostic}"
    );
}

const MALFORMED: &str =
    r#"{"data":{"private":"secret-malformed-marker"},"errors":[{"message":1}]}"#;
const TRUNCATED: &str = r#"{"data":{"private":"secret-malformed-marker"},"errors":[{"message":1"#;
const PREFIXED: &str =
    r#")]}',{"data":{"private":"secret-malformed-marker"},"errors":[{"message":1}]}"#;

/// Malformed problem lists must never reveal discarded response data.
#[rstest]
#[case::success(StatusCode::OK, MALFORMED)]
#[case::permanent(StatusCode::BAD_REQUEST, MALFORMED)]
#[case::server_wait(StatusCode::SERVICE_UNAVAILABLE, MALFORMED)]
#[case::truncated_permanent(StatusCode::BAD_REQUEST, TRUNCATED)]
#[case::truncated_server_wait(StatusCode::SERVICE_UNAVAILABLE, TRUNCATED)]
#[case::prefixed_permanent(StatusCode::BAD_REQUEST, PREFIXED)]
#[case::prefixed_server_wait(StatusCode::SERVICE_UNAVAILABLE, PREFIXED)]
#[case::html_prefix(StatusCode::BAD_REQUEST, r#"<html>{"data":"secret-malformed-marker"}"#)]
#[tokio::test]
async fn malformed_problem_list_omits_data_from_command_and_retry_trace(
    #[case] status: StatusCode,
    #[case] envelope: &'static str,
) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let requests = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&requests);
    *handler.lock().expect("configure responder") = Box::new(move |_request| {
        let first = hits.fetch_add(1, Ordering::SeqCst) == 0;
        let response_status = if first {
            status
        } else {
            StatusCode::BAD_REQUEST
        };
        let body = if first { envelope } else { "{}" };
        Response::builder()
            .status(response_status)
            .header("retry-after", "0")
            .body(Full::from(body))
            .expect("valid scripted response")
    });
    let output = task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create config sandbox");
        isolated_vk_cmd(addr)
            .env("RUST_LOG", "warn")
            .env("HOME", dir.path())
            .current_dir(dir.path())
            .args(["pr", PR_URL])
            .output()
            .expect("run the PR command")
    })
    .await
    .expect("join the command worker");
    shutdown.shutdown().await;
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "malformed response must fail");
    let notice = if envelope == MALFORMED {
        "partial data discarded"
    } else {
        "response body omitted"
    };
    assert!(
        diagnostic.contains(notice),
        "unsafe or missing data notice: {diagnostic}"
    );
    assert!(
        !diagnostic.contains("secret-malformed-marker"),
        "diagnostic must omit response data: {diagnostic}"
    );
    if status == StatusCode::SERVICE_UNAVAILABLE {
        assert!(
            diagnostic.contains("retrying GraphQL query"),
            "no retry warning: {diagnostic}"
        );
        assert!(
            requests.load(Ordering::SeqCst) >= 2,
            "server wait must retry"
        );
    }
}
