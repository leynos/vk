//! Process-level precedence checks for the production `load_and_merge` path.
//!
//! The in-process merge suites inject an environment. These tests run the real
//! `vk` binary, whose `main` merges subcommand configuration through the
//! process environment, and observe precedence through the one signal that
//! needs no GitHub access: a file value of the wrong type fails the merge only
//! when no higher-precedence source replaces it. When the merge succeeds the
//! binary reaches a local stub server, which proves it got past the merge.

use assert_cmd::prelude::*;
use predicates::prelude::*;
use rstest::rstest;
use std::process::Command;

#[path = "support/capfs.rs"]
mod capfs;
#[path = "support/stub.rs"]
mod stub;

use stub::StubServer;

/// Run `vk pr` against a config file whose `show_outdated` has the wrong type.
///
/// HOME and the XDG locations name the config directory so the host's own
/// configuration cannot take part, and the API endpoint is `stub`.
fn run_with_bad_file_value(
    stub: &StubServer,
    show_outdated_env: Option<&str>,
) -> assert_cmd::assert::Assert {
    let dir = tempfile::tempdir().expect("create temp dir");
    let path = dir.path().join(".vk.toml");
    capfs::write_file(&path, "[cmds.pr]\nshow_outdated = \"later\"\n").expect("write config");

    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear()
        .env("VK_CONFIG_PATH", &path)
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CONFIG_DIRS", dir.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .current_dir(dir.path())
        .args(["--repo", "foo/bar", "pr", "1"]);
    if let Some(value) = show_outdated_env {
        cmd.env("VK_CMDS_PR_SHOW_OUTDATED", value);
    }
    cmd.assert()
}

/// How a test passes the explicit selector to the binary.
#[derive(Clone, Copy)]
enum SelectorKind {
    /// `VK_CONFIG_PATH` in the child environment.
    Environment,
    /// `--config-path` before the subcommand.
    BeforeSubcommand,
    /// `--config-path` after the subcommand and its positional arguments.
    AfterSubcommand,
}

/// Run `vk pr` with an optional automatic file and a selected `selected.toml`.
fn run_with_selected_file(
    stub: &StubServer,
    automatic: Option<(&str, &str)>,
    selected_content: &str,
    selector: SelectorKind,
) -> assert_cmd::assert::Assert {
    let dir = tempfile::tempdir().expect("create temp dir");
    if let Some((name, content)) = automatic {
        capfs::write_file(&dir.path().join(name), content).expect("write automatic config");
    }
    let selected = dir.path().join("selected.toml");
    capfs::write_file(&selected, selected_content).expect("write selected config");

    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CONFIG_DIRS", dir.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .current_dir(dir.path());
    match selector {
        SelectorKind::Environment => {
            cmd.env("VK_CONFIG_PATH", &selected)
                .args(["--repo", "foo/bar", "pr", "1"]);
        }
        SelectorKind::BeforeSubcommand => {
            cmd.arg("--config-path")
                .arg(&selected)
                .args(["--repo", "foo/bar", "pr", "1"]);
        }
        SelectorKind::AfterSubcommand => {
            cmd.args(["--repo", "foo/bar", "pr", "1", "--config-path"])
                .arg(&selected);
        }
    }
    cmd.assert()
}

#[rstest]
#[case::environment(SelectorKind::Environment)]
#[case::before_subcommand(SelectorKind::BeforeSubcommand)]
#[case::after_subcommand(SelectorKind::AfterSubcommand)]
fn selected_file_supplies_subcommand_values(#[case] selector: SelectorKind) {
    let stub = StubServer::start();

    run_with_selected_file(
        &stub,
        None,
        "[cmds.pr]\nshow_outdated = \"later\"\n",
        selector,
    )
    .failure()
    .stderr(predicate::str::contains("configuration error"));
}

#[test]
fn automatic_subcommand_values_cannot_hide_a_selected_file_defect() {
    let stub = StubServer::start();

    run_with_selected_file(
        &stub,
        Some((".vk.toml", "[cmds.pr]\nshow_outdated = true\n")),
        "[cmds.pr]\nshow_outdated = \"later\"\n",
        SelectorKind::Environment,
    )
    .failure()
    .stderr(predicate::str::contains("configuration error"));
}

#[test]
fn selected_file_replaces_conflicting_automatic_subcommand_values() {
    let stub = StubServer::start();

    run_with_selected_file(
        &stub,
        Some((".vk.toml", "[cmds.pr]\nshow_outdated = \"later\"\n")),
        "[cmds.pr]\nshow_outdated = true\n",
        SelectorKind::Environment,
    )
    .failure()
    .stderr(predicate::str::contains("configuration error").not());

    let requests = stub.requests();
    assert!(
        !requests.is_empty(),
        "the selected file must replace the conflicting automatic file: {requests:?}"
    );
}

/// Run `vk pr` with a CLI-selected file and an environment-selected file.
fn run_with_two_selectors(
    stub: &StubServer,
    cli_content: &str,
    env_content: &str,
) -> assert_cmd::assert::Assert {
    let dir = tempfile::tempdir().expect("create temp dir");
    let cli = dir.path().join("cli.toml");
    let env = dir.path().join("env.toml");
    capfs::write_file(&cli, cli_content).expect("write CLI-selected config");
    capfs::write_file(&env, env_content).expect("write environment-selected config");

    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear()
        .env("VK_CONFIG_PATH", &env)
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CONFIG_DIRS", dir.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .current_dir(dir.path())
        .arg("--config-path")
        .arg(&cli)
        .args(["--repo", "foo/bar", "pr", "1"]);
    cmd.assert()
}

#[test]
fn cli_selected_file_wins_over_a_loaded_environment_selector() {
    let stub = StubServer::start();

    run_with_two_selectors(
        &stub,
        "[cmds.pr]\nshow_outdated = \"later\"\n",
        "[cmds.pr]\nshow_outdated = true\n",
    )
    .failure()
    .stderr(predicate::str::contains("configuration error"));
    assert!(
        stub.requests().is_empty(),
        "the CLI-selected file must determine the subcommand values: {:?}",
        stub.requests()
    );
}

#[test]
fn a_malformed_environment_subcommand_section_is_ignored_when_the_cli_selector_wins() {
    let stub = StubServer::start();

    run_with_two_selectors(
        &stub,
        "[cmds.pr]\nshow_outdated = true\n",
        "[cmds.pr]\nshow_outdated = \"later\"\n",
    )
    .failure()
    .stderr(predicate::str::contains("configuration error").not());

    let requests = stub.requests();
    assert!(
        !requests.is_empty(),
        "the CLI-selected file must reach the API despite the environment file: {requests:?}"
    );
}

#[test]
fn missing_environment_selector_fails_even_when_the_cli_selector_loads() {
    let stub = StubServer::start();
    let dir = tempfile::tempdir().expect("create temp dir");
    let cli = dir.path().join("cli.toml");
    let missing = dir.path().join("missing.toml");
    capfs::write_file(&cli, "repo = \"cli\"\n").expect("write CLI-selected config");

    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear()
        .env("VK_CONFIG_PATH", &missing)
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CONFIG_DIRS", dir.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .current_dir(dir.path())
        .arg("--config-path")
        .arg(&cli)
        .args(["--repo", "foo/bar", "pr", "1"]);

    cmd.assert().failure().stderr(
        predicate::str::contains("configuration error")
            .and(predicate::str::contains("missing.toml")),
    );
    assert!(
        stub.requests().is_empty(),
        "a missing environment selector must fail before any request: {:?}",
        stub.requests()
    );
}

#[test]
fn empty_cli_selector_is_rejected_before_any_request() {
    let stub = StubServer::start();
    let dir = tempfile::tempdir().expect("create temp dir");

    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CONFIG_DIRS", dir.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .current_dir(dir.path())
        .args(["--config-path=", "--repo", "foo/bar", "pr", "1"]);

    cmd.assert()
        .failure()
        .stderr(predicate::str::contains("config-path"));
    assert!(
        stub.requests().is_empty(),
        "an empty selector must fail before any API request: {:?}",
        stub.requests()
    );
}

#[test]
fn literal_config_path_after_the_terminator_is_a_file_filter() {
    let stub = StubServer::start();
    let dir = tempfile::tempdir().expect("create temp dir");

    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CONFIG_DIRS", dir.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .current_dir(dir.path())
        .args([
            "--repo",
            "foo/bar",
            "pr",
            "1",
            "--",
            "--config-path=missing.toml",
        ]);

    cmd.assert()
        .failure()
        .stderr(predicate::str::contains("configuration error").not());

    let requests = stub.requests();
    assert!(
        !requests.is_empty(),
        "a literal argument after `--` must not be treated as a selector: {requests:?}"
    );
}

#[rstest]
fn file_value_of_the_wrong_type_fails_the_merge_without_an_environment_override() {
    let stub = StubServer::start();

    run_with_bad_file_value(&stub, None)
        .failure()
        .stderr(predicate::str::contains("configuration error"));

    assert!(
        stub.requests().is_empty(),
        "a failed merge must not reach the API: {:?}",
        stub.requests()
    );
}

#[rstest]
fn environment_value_replaces_the_file_value_before_it_is_deserialized() {
    let stub = StubServer::start();

    run_with_bad_file_value(&stub, Some("true"))
        .failure()
        .stderr(predicate::str::contains("configuration error").not());

    let requests = stub.requests();
    assert!(
        !requests.is_empty() && requests.iter().all(|line| line.starts_with("POST ")),
        "the merged configuration should reach the API with GraphQL POST requests: {requests:?}"
    );
}

#[rstest]
#[case::before(SelectorKind::BeforeSubcommand)]
#[case::after(SelectorKind::AfterSubcommand)]
fn cli_selector_supplies_global_values(#[case] selector: SelectorKind) {
    let stub = StubServer::start();
    let dir = tempfile::tempdir().expect("create isolated configuration directory");
    let selected = dir.path().join("selected.toml");
    capfs::write_file(&dir.path().join(".vk.toml"), "repo = 42\n").expect("write decoy");
    capfs::write_file(
        &selected,
        "repo = \"selected/repository\"\ntranscript = \"selected-transcript.jsonl\"\n",
    )
    .expect("write selected global settings");
    let mut command = Command::cargo_bin("vk").expect("binary");
    command
        .env_clear()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CONFIG_DIRS", dir.path())
        .env("GITHUB_GRAPHQL_URL", stub.url())
        .current_dir(dir.path());
    match selector {
        SelectorKind::BeforeSubcommand | SelectorKind::Environment => {
            command
                .arg("--config-path")
                .arg(&selected)
                .args(["pr", "1"]);
        }
        SelectorKind::AfterSubcommand => {
            command.args(["pr", "1", "--config-path"]).arg(&selected);
        }
    }
    command
        .assert()
        .failure()
        .stderr(predicate::str::contains("configuration error").not());
    let capability = cap_std::fs::Dir::open_ambient_dir(dir.path(), cap_std::ambient_authority())
        .expect("open fixture directory");
    let transcript = capability
        .read_to_string("selected-transcript.jsonl")
        .expect("selected global transcript setting must create output");
    let exchanges: Vec<serde_json::Value> = transcript
        .lines()
        .map(|line| serde_json::from_str(line).expect("valid transcript exchange"))
        .collect();
    assert!(
        !exchanges.is_empty(),
        "the configured transcript must record an exchange"
    );
    for exchange in exchanges {
        assert_eq!(
            exchange
                .pointer("/request/variables/owner")
                .and_then(serde_json::Value::as_str),
            Some("selected"),
            "the configured owner must be sent: {exchange}"
        );
        assert_eq!(
            exchange
                .pointer("/request/variables/name")
                .and_then(serde_json::Value::as_str),
            Some("repository"),
            "the configured repository name must be sent: {exchange}"
        );
    }
    assert!(
        !stub.requests().is_empty(),
        "the configured repository must reach the API"
    );
}
