//! Process regressions for malformed explicit repository defaults.
//!
//! A valid Git origin makes a mistaken fallback observable through a GitHub
//! request. Each invalid default must fail before that request is sent.

use assert_cmd::prelude::*;
use rstest::rstest;
use serde_json::Value;
use std::process::Command;

#[path = "support/capfs.rs"]
mod capfs;
#[path = "support/stub.rs"]
mod stub;

use stub::StubServer;

/// The source that supplies an invalid explicit repository.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// `--repo` on the command line.
    Cli,
    /// `VK_REPO` in the child environment.
    Environment(&'static str),
    /// `repo` in an explicitly selected configuration file.
    Configuration(&'static str),
}

/// Create a Git checkout whose origin can expose a fallback.
fn checkout_with_origin() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create Git checkout");
    let init = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(dir.path())
        .output()
        .expect("start git init");
    assert!(init.status.success(), "git init must succeed: {init:?}");
    let remote = Command::new("git")
        .args([
            "remote",
            "add",
            "origin",
            "https://github.com/origin-owner/origin-repo.git",
        ])
        .current_dir(dir.path())
        .output()
        .expect("configure origin");
    assert!(
        remote.status.success(),
        "git remote add must succeed: {remote:?}"
    );
    dir
}

#[rstest]
#[case::padded(Source::Environment(" typo-no-slash "), "issue", "1")]
#[case::boolean(Source::Environment("true"), "pr", "1")]
#[case::lookalike(Source::Environment("https://notgithub.com/a/b"), "issue", "1")]
#[case::extra_path(Source::Environment("https://github.com/a/b/extra"), "issue", "1")]
#[case::cli_issue(Source::Cli, "issue", "1")]
#[case::cli_pr(Source::Cli, "pr", "1")]
#[case::cli_resolve(Source::Cli, "resolve", "1#discussion_r5")]
#[case::env_issue(Source::Environment("typo-no-slash"), "issue", "1")]
#[case::env_pr(Source::Environment("typo-no-slash"), "pr", "1")]
#[case::env_resolve(Source::Environment("typo-no-slash"), "resolve", "1#discussion_r5")]
#[case::config_bool(Source::Configuration("repo = true"), "issue", "1")]
#[case::config_table(Source::Configuration("[repo]\nname='test'"), "pr", "1")]
#[case::config_list(Source::Configuration("repo = [1]"), "resolve", "1#discussion_r5")]
#[case::config_issue(Source::Configuration(r#"repo = "typo-no-slash""#), "issue", "1")]
#[case::config_pr(Source::Configuration(r#"repo = "typo-no-slash""#), "pr", "1")]
#[case::config_resolve(
    Source::Configuration(r#"repo = "typo-no-slash""#),
    "resolve",
    "1#discussion_r5"
)]
#[case::cli_full_url(
    Source::Cli,
    "resolve",
    "https://github.com/owner/repo/pull/1#discussion_r5"
)]
#[case::env_full_url(
    Source::Environment("typo-no-slash"),
    "issue",
    "https://github.com/owner/repo/issues/1"
)]
#[case::config_full_url(
    Source::Configuration(r#"repo = "typo-no-slash""#),
    "pr",
    "https://github.com/owner/repo/pull/1"
)]
fn malformed_default_never_falls_back_to_origin(
    #[case] source: Source,
    #[case] command: &str,
    #[case] reference: &str,
) {
    let checkout = checkout_with_origin();
    let trace = checkout.path().join("git.trace");
    let stub = StubServer::start();
    let mut invocation = Command::cargo_bin("vk").expect("vk binary");
    invocation
        .env_clear()
        .env("GIT_TRACE", &trace)
        .env("NO_COLOR", "1")
        .env("HOME", checkout.path())
        .env("XDG_CONFIG_HOME", checkout.path())
        .env("XDG_CONFIG_DIRS", checkout.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .env("GITHUB_TOKEN", "test-token")
        .current_dir(checkout.path());
    match source {
        Source::Cli => {
            invocation.args(["--repo", "typo-no-slash"]);
        }
        Source::Environment(value) => {
            invocation.env("VK_REPO", value);
        }
        Source::Configuration(content) => {
            let path = checkout.path().join("selected.toml");
            capfs::write_file(&path, content).expect("write selected configuration");
            invocation.env("VK_CONFIG_PATH", path);
        }
    }
    let output = invocation
        .args([command, reference])
        .output()
        .expect("run vk command");
    assert_eq!(
        output.status.code(),
        Some(2),
        "invalid {source:?} repo must be usage error: {output:?}"
    );
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    let expected_source = match source {
        Source::Cli => "--repo",
        Source::Environment(_) => "VK_REPO",
        Source::Configuration(_) => "configuration repo",
    };
    assert!(
        diagnostic.contains(expected_source),
        "diagnostic must name {expected_source}: {diagnostic}"
    );
    assert!(
        !trace.try_exists().expect("inspect Git trace"),
        "Git ran with {source:?}"
    );
    assert!(
        stub.requests().is_empty(),
        "invalid {source:?} repo must not contact GitHub"
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_environment_repository_names_vk_repo() {
    use std::os::unix::ffi::OsStringExt;

    let checkout = checkout_with_origin();
    let stub = StubServer::start();
    let mut invocation = Command::cargo_bin("vk").expect("vk binary");
    let output = invocation
        .env_clear()
        .env("HOME", checkout.path())
        .env("XDG_CONFIG_HOME", checkout.path())
        .env(
            "VK_REPO",
            std::ffi::OsString::from_vec(b"owner/\xffrepo".to_vec()),
        )
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .current_dir(checkout.path())
        .args(["issue", "1"])
        .output()
        .expect("run vk with non-UTF-8 repository");

    assert_eq!(
        output.status.code(),
        Some(2),
        "invalid repository is a usage error: {output:?}"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("VK_REPO"),
        "diagnostic must name the environment source: {output:?}"
    );
    assert!(
        stub.requests().is_empty(),
        "invalid environment repository must not reach GitHub"
    );
}

#[rstest]
#[case::environment(true, "cli-owner/cli-repo")]
#[case::configuration(false, "cli-owner/cli-repo")]
#[case::username_https(false, "https://username@github.com/cli-owner/cli-repo.git")]
fn valid_cli_repository_overrides_invalid_lower_layer(
    #[case] environment: bool,
    #[case] selected_repo: &str,
) {
    let checkout = checkout_with_origin();
    let stub = StubServer::start();
    let mut invocation = Command::cargo_bin("vk").expect("vk binary");
    invocation.env_clear();
    if environment {
        invocation.env("VK_REPO", "true");
    } else {
        let path = checkout.path().join("selected.toml");
        capfs::write_file(&path, "repo = true").expect("write typed repo");
        invocation.env("VK_CONFIG_PATH", path);
    }
    let output = invocation
        .env("HOME", checkout.path())
        .env("XDG_CONFIG_HOME", checkout.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .env("GITHUB_TOKEN", "test-token")
        .current_dir(checkout.path())
        .args(["--repo", selected_repo, "issue", "1"])
        .output()
        .expect("run vk with valid CLI repository");

    assert_ne!(
        output.status.code(),
        Some(2),
        "CLI repository must override lower layers: {output:?}"
    );
    assert!(
        !stub.requests().is_empty(),
        "valid CLI repository must reach the API stub"
    );
    let requests = stub.requests();
    let body = requests
        .first()
        .and_then(|request| request.split_once('\n').map(|(_, body)| body))
        .expect("GraphQL request body must be recorded");
    let request: Value = serde_json::from_str(body).expect("GraphQL request body is JSON");
    assert_eq!(
        request.pointer("/variables/owner").and_then(Value::as_str),
        Some("cli-owner"),
        "CLI owner must win over the invalid lower layer: {request}"
    );
    assert_eq!(
        request.pointer("/variables/name").and_then(Value::as_str),
        Some("cli-repo"),
        "CLI repository must win over the invalid lower layer: {request}"
    );
}
