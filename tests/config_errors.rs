//! Behavioural tests covering configuration error reporting.
//!
//! These tests run the `vk` binary with intentionally broken or missing
//! configuration so we assert that config-loading failures are reported
//! consistently and before any GitHub request.

use assert_cmd::prelude::*;
use predicates::prelude::*;
use std::path::Path;
use std::process::Command;

#[path = "support/capfs.rs"]
mod capfs;

/// Build a `vk` command whose discovery roots all point at `dir`.
fn isolated_vk(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_CONFIG_DIRS", dir)
        .env_remove("APPDATA")
        .env_remove("LOCALAPPDATA");
    cmd
}

/// Arguments that reach the local merge without needing a resolved PR.
fn pr_arguments() -> [&'static str; 4] {
    ["--repo", "foo/bar", "pr", "1"]
}

#[test]
fn invalid_config_file_reports_configuration_error() {
    let dir = tempfile::tempdir().expect("create temp dir");
    capfs::write_file(&dir.path().join(".vk.toml"), "repo = \"automatic\"\n")
        .expect("write automatic config");
    let path = dir.path().join("broken.toml");
    capfs::write_file(&path, "not = [valid").expect("write broken config");

    let mut cmd = isolated_vk(dir.path());
    cmd.env("VK_CONFIG_PATH", &path).args(pr_arguments());

    cmd.assert().failure().stderr(
        predicate::str::contains("configuration error")
            .and(predicate::str::contains("broken.toml")),
    );
}

#[test]
fn missing_environment_selected_config_file_fails_the_run() {
    let dir = tempfile::tempdir().expect("create temp dir");
    capfs::write_file(&dir.path().join(".vk.toml"), "repo = \"automatic\"\n")
        .expect("write automatic config");
    let missing = dir.path().join("missing.toml");

    let mut cmd = isolated_vk(dir.path());
    cmd.env("VK_CONFIG_PATH", &missing).args(pr_arguments());

    cmd.assert().failure().stderr(
        predicate::str::contains("configuration error")
            .and(predicate::str::contains("missing.toml")),
    );
}

#[test]
fn missing_cli_selected_config_file_fails_the_run() {
    let dir = tempfile::tempdir().expect("create temp dir");
    capfs::write_file(&dir.path().join(".vk.toml"), "repo = \"automatic\"\n")
        .expect("write automatic config");
    let missing = dir.path().join("missing.toml");

    let mut cmd = isolated_vk(dir.path());
    cmd.arg("--config-path").arg(&missing).args(pr_arguments());

    cmd.assert().failure().stderr(
        predicate::str::contains("configuration error")
            .and(predicate::str::contains("missing.toml")),
    );
}
