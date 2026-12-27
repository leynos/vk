//! Process checks for pure references and fallible local Git discovery.

use std::process::Command;

use rstest::rstest;

#[path = "support/stub.rs"]
mod stub;
use stub::StubServer;

/// Launch `vk` without ambient configuration or credentials.
fn invocation(dir: &std::path::Path, stub: &StubServer) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vk"));
    command
        .env_clear()
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_CONFIG_DIRS", dir)
        .env("NO_COLOR", "1")
        .env("GITHUB_TOKEN", "test-token")
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(dir);
    command
}

#[rstest]
#[case::issue("issue", "https://github.com/o/r/issues/1")]
#[case::pr("pr", "https://github.com/o/r/pull/1")]
#[case::resolve("resolve", "https://github.com/o/r/pull/1#discussion_r5")]
fn explicit_url_does_not_launch_git(#[case] subcommand: &str, #[case] reference: &str) {
    let dir = tempfile::tempdir().expect("isolated working directory");
    let stub = StubServer::start();
    let output = invocation(dir.path(), &stub)
        .env("PATH", "")
        .args([subcommand, reference])
        .output()
        .expect("start vk");
    assert!(
        !stub.requests().is_empty(),
        "explicit URL must reach the API without Git: {output:?}"
    );
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("Git repository discovery failed"),
        "explicit URL must not attempt Git: {output:?}"
    );
}

#[test]
fn missing_git_executable_is_a_discovery_error() {
    let dir = tempfile::tempdir().expect("isolated working directory");
    let stub = StubServer::start();
    let output = invocation(dir.path(), &stub)
        .env("PATH", "")
        .args(["issue", "1"])
        .output()
        .expect("start vk");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostic.contains("Git repository discovery failed"),
        "failed Git spawn must propagate: {diagnostic}"
    );
    assert!(
        stub.requests().is_empty(),
        "no API request before discovery"
    );
}

#[test]
fn missing_remote_is_a_missing_repository() {
    let dir = tempfile::tempdir().expect("isolated working directory");
    let init = Command::new("git")
        .args(["init", "--quiet"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(dir.path())
        .output()
        .expect("start git init");
    assert!(init.status.success(), "git init must succeed: {init:?}");
    assert!(
        dir.path().join(".git/HEAD").is_file(),
        "Git must initialise the fixture checkout"
    );
    let stub = StubServer::start();
    let output = invocation(dir.path(), &stub)
        .env("RUST_LOG", "vk::git_discovery=debug")
        .args(["issue", "1"])
        .output()
        .expect("start vk");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostic.contains("Git query finished")
            && diagnostic.contains("Origin")
            && diagnostic.contains("elapsed")
            && diagnostic.contains("status"),
        "the CLI must report safe Git diagnostics: {diagnostic}"
    );
    assert!(
        !diagnostic.contains(dir.path().to_string_lossy().as_ref())
            && !diagnostic.contains("No such remote")
            && !diagnostic.contains("test-token"),
        "Git diagnostics must omit paths, stderr and credentials"
    );
    assert!(
        diagnostic.contains("unable to determine repository"),
        "missing remote must report absence: {diagnostic}"
    );
    assert!(
        !diagnostic.contains("Git repository discovery failed"),
        "missing remote is not a Git process failure: {diagnostic}"
    );
    assert!(
        stub.requests().is_empty(),
        "no API request without a repository"
    );
}

#[rstest]
#[case::missing_discussion("resolve", "42")]
#[case::invalid_fragment("pr", "#discussion_rabc")]
fn invalid_command_reference_precedes_git(#[case] command: &str, #[case] reference: &str) {
    let dir = tempfile::tempdir().expect("isolated working directory");
    let stub = StubServer::start();
    let output = invocation(dir.path(), &stub)
        .env("PATH", "")
        .args([command, reference])
        .output()
        .expect("start vk");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "invalid input must fail");
    assert!(
        diagnostic.contains("invalid reference"),
        "reference validation must precede Git: {diagnostic}"
    );
    assert!(
        stub.requests().is_empty(),
        "invalid input must not contact GitHub"
    );
}

#[rstest]
#[case::outside_checkout(false, "unable to determine repository")]
#[case::missing_git(true, "Git repository discovery failed")]
fn branch_lookup_distinguishes_an_absent_checkout_from_git_failure(
    #[case] missing_git: bool,
    #[case] expected: &str,
) {
    let dir = tempfile::tempdir().expect("empty directory outside Git");
    let stub = StubServer::start();
    let mut command = invocation(dir.path(), &stub);
    command.env(
        "GIT_CEILING_DIRECTORIES",
        dir.path().parent().expect("temporary parent"),
    );
    if missing_git {
        command.env("PATH", "");
    }
    let output = command.arg("pr").output().expect("start vk");
    assert_eq!(
        output.status.code(),
        Some(1),
        "branch lookup must report a discovery failure"
    );
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostic.contains(expected),
        "expected {expected:?}, got {diagnostic:?}"
    );
    assert!(
        stub.requests().is_empty(),
        "an absent branch must prevent dispatch"
    );
}
