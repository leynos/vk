//! E2E tests for handling outdated review threads.
//!
//! Each case runs the binary against the local MITM server and asserts the
//! rendered stdout. Cases can add a selected configuration file, environment
//! values, and CLI arguments to exercise precedence at the executable boundary.

use assert_cmd::prelude::*;
use predicates::{prelude::*, str::contains};
use rstest::rstest;
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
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

/// One linked discussion and the visibility outcome expected from the binary.
struct LinkedDiscussionCase {
    is_outdated: bool,
    is_resolved: bool,
    comment_id: u64,
    show_outdated: bool,
    expected_output: &'static str,
}

#[rstest]
#[case::current(LinkedDiscussionCase {
    is_outdated: false,
    is_resolved: false,
    comment_id: 7,
    show_outdated: false,
    expected_output: "obsolete",
})]
#[case::current_with_flag(LinkedDiscussionCase {
    is_outdated: false,
    is_resolved: false,
    comment_id: 7,
    show_outdated: true,
    expected_output: "obsolete",
})]
#[case::resolved(LinkedDiscussionCase {
    is_outdated: false,
    is_resolved: true,
    comment_id: 7,
    show_outdated: false,
    expected_output: "obsolete",
})]
#[case::resolved_with_flag(LinkedDiscussionCase {
    is_outdated: false,
    is_resolved: true,
    comment_id: 7,
    show_outdated: true,
    expected_output: "obsolete",
})]
#[case::outdated(LinkedDiscussionCase {
    is_outdated: true,
    is_resolved: false,
    comment_id: 7,
    show_outdated: false,
    expected_output: "--show-outdated",
})]
#[case::outdated_with_flag(LinkedDiscussionCase {
    is_outdated: true,
    is_resolved: false,
    comment_id: 7,
    show_outdated: true,
    expected_output: "obsolete",
})]
#[case::missing(LinkedDiscussionCase {
    is_outdated: true,
    is_resolved: false,
    comment_id: 8,
    show_outdated: false,
    expected_output: "comment 8 not found",
})]
#[case::missing_with_flag(LinkedDiscussionCase {
    is_outdated: true,
    is_resolved: false,
    comment_id: 8,
    show_outdated: true,
    expected_output: "comment 8 not found",
})]
#[tokio::test]
async fn linked_discussion_reports_its_visibility(#[case] case: LinkedDiscussionCase) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let mut response: serde_json::Value =
        serde_json::from_str(THREADS_BODY).expect("parse fixture");
    let thread = response
        .pointer_mut("/data/repository/pullRequest/reviewThreads/nodes/0")
        .expect("fixture contains a thread");
    thread["isOutdated"] = case.is_outdated.into();
    thread["isResolved"] = case.is_resolved.into();
    *thread
        .pointer_mut("/comments/nodes/0/url")
        .expect("first comment URL") = format!("{PR_URL}#discussion_r7").into();
    set_sequential_responder(
        &handler,
        vec![
            response.to_string(),
            include_str!("fixtures/reviews_empty.json").to_owned(),
        ],
    );
    let output = task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create sandbox");
        let mut cmd = isolated_vk_cmd(addr);
        cmd.current_dir(dir.path())
            .env("HOME", dir.path())
            .args(["pr", &format!("{PR_URL}#discussion_r{}", case.comment_id)]);
        if case.show_outdated {
            cmd.arg("-o");
        }
        cmd.output().expect("run vk pr")
    })
    .await;
    shutdown.shutdown().await;
    let assertion = output.expect("join command").assert();
    if case.comment_id == 8 {
        assertion
            .code(3)
            .stderr(contains(case.expected_output))
            .stdout(contains("obsolete").not());
    } else if case.is_outdated && !case.show_outdated {
        assertion
            .success()
            .stdout(contains(case.expected_output))
            .stdout(contains("This discussion is outdated."))
            .stdout(contains("obsolete").not());
    } else {
        assertion.success().stdout(contains(case.expected_output));
    }
}

#[rstest]
#[case::without_flag(false)]
#[case::with_flag(true)]
#[tokio::test]
async fn missing_discussion_in_an_empty_pull_request_exits_three(#[case] show_outdated: bool) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    set_sequential_responder(
        &handler,
        vec![include_str!("fixtures/review_threads_empty.json").to_owned()],
    );
    let output = task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create sandbox");
        let mut cmd = isolated_vk_cmd(addr);
        cmd.current_dir(dir.path())
            .env("HOME", dir.path())
            .args(["pr", &format!("{PR_URL}#discussion_r7")]);
        if show_outdated {
            cmd.arg("-o");
        }
        cmd.output().expect("run vk pr")
    })
    .await;
    shutdown.shutdown().await;

    output
        .expect("join command")
        .assert()
        .code(3)
        .stderr(contains("comment 7 not found"))
        .stdout(contains("No unresolved comments").not());
}
