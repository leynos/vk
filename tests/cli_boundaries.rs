//! Process tests for help, version, and configuration-failure boundaries.
//!
//! These runs assert exit status, stdout, stderr, credential handling, and
//! that a command which should fail before the API never opens a connection.

use assert_cmd::prelude::*;
use predicates::prelude::*;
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

#[test]
fn help_exits_zero_without_credentials_or_requests() {
    let (listener, url) = unreachable_endpoint();
    let mut cmd = isolated_vk();
    cmd.env("GITHUB_GRAPHQL_URL", &url)
        .env("GITHUB_TOKEN", SENTINEL)
        .env("VK_GITHUB_TOKEN", SENTINEL)
        .arg("--help");

    cmd.assert()
        .success()
        .stdout(predicate::str::contains("Usage:").and(predicate::str::contains(SENTINEL).not()))
        .stderr(predicate::str::is_empty());

    assert_no_connection(&listener);
}

#[test]
fn version_exits_zero_without_credentials_or_requests() {
    let (listener, url) = unreachable_endpoint();
    let mut cmd = isolated_vk();
    cmd.env("GITHUB_GRAPHQL_URL", &url)
        .env("GITHUB_TOKEN", SENTINEL)
        .env("VK_GITHUB_TOKEN", SENTINEL)
        .arg("--version");

    cmd.assert()
        .success()
        .stdout(
            predicate::str::contains(env!("CARGO_PKG_VERSION"))
                .and(predicate::str::contains(SENTINEL).not()),
        )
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
