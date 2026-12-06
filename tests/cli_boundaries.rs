//! Process tests for help, version, and configuration-failure boundaries.
//!
//! These runs assert exit status, stdout, stderr, credential handling, and
//! that a command which should fail before the API never opens a connection.

use assert_cmd::prelude::*;
use predicates::prelude::*;
use rstest::rstest;
use std::net::TcpListener;
use std::process::Command;

#[path = "support/capfs.rs"]
mod capfs;

/// A value that must never appear in process output.
const SENTINEL: &str = "credential-sentinel-7f3a";

/// Build a `vk` command with no inherited environment.
fn isolated_vk() -> Command {
    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear().env("NO_COLOR", "1");
    cmd
}

/// Bind a loopback port that records whether any connection arrives.
fn unreachable_endpoint() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind the observation port");
    listener
        .set_nonblocking(true)
        .expect("make the observation port non-blocking");
    let url = format!(
        "http://{}",
        listener.local_addr().expect("observation address")
    );
    (listener, url)
}

/// Assert that no client connected to `listener`.
fn assert_no_connection(listener: &TcpListener) {
    match listener.accept() {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("an unexpected connection arrived: {other:?}"),
    }
}

/// Whether a command runs with credentials available.
#[derive(Clone, Copy)]
enum Credentials {
    /// Neither token variable is set.
    Absent,
    /// Both token variables hold the sentinel.
    Sentinel,
}

#[rstest]
#[case::help_without_credentials("--help", Credentials::Absent)]
#[case::help_with_sentinel("--help", Credentials::Sentinel)]
#[case::version_without_credentials("--version", Credentials::Absent)]
#[case::version_with_sentinel("--version", Credentials::Sentinel)]
fn help_and_version_exit_zero_without_requests(
    #[case] flag: &str,
    #[case] credentials: Credentials,
) {
    let (listener, url) = unreachable_endpoint();
    let mut cmd = isolated_vk();
    cmd.env("GITHUB_GRAPHQL_URL", &url).arg(flag);
    if matches!(credentials, Credentials::Sentinel) {
        cmd.env("GITHUB_TOKEN", SENTINEL)
            .env("VK_GITHUB_TOKEN", SENTINEL);
    }

    let expected = if flag == "--help" {
        "Usage:"
    } else {
        env!("CARGO_PKG_VERSION")
    };
    cmd.assert()
        .success()
        .stdout(predicate::str::contains(expected).and(predicate::str::contains(SENTINEL).not()))
        .stderr(predicate::str::is_empty());

    assert_no_connection(&listener);
}

#[test]
fn configuration_failure_uses_exit_one_and_leaks_no_credential() {
    let (listener, url) = unreachable_endpoint();
    let dir = tempfile::tempdir().expect("create temp dir");
    let broken = dir.path().join("broken.toml");
    capfs::write_file(&broken, "not = [valid").expect("write broken config");

    let mut cmd = isolated_vk();
    cmd.env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CONFIG_DIRS", dir.path())
        .env("VK_CONFIG_PATH", &broken)
        .env("GITHUB_GRAPHQL_URL", &url)
        .env("GITHUB_TOKEN", SENTINEL)
        .env("VK_GITHUB_TOKEN", SENTINEL)
        .args(["--repo", "foo/bar", "pr", "1"]);

    cmd.assert()
        .code(1)
        .stdout(predicate::str::is_empty())
        .stderr(
            predicate::str::contains("configuration error")
                .and(predicate::str::contains(SENTINEL).not()),
        );

    assert_no_connection(&listener);
}
