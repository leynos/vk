//! Behavioural tests covering configuration error reporting.
//!
//! These tests run the `vk` binary with intentionally broken or missing
//! configuration so we assert that config-loading failures are reported
//! consistently and before any GitHub request.

use assert_cmd::prelude::*;
use predicates::prelude::*;
use rstest::{fixture, rstest};
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "support/capfs.rs"]
mod capfs;

/// Build a `vk` command whose discovery roots all point at `dir`.
fn isolated_vk(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env_clear()
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_CONFIG_DIRS", dir)
        .env("NO_COLOR", "1")
        .current_dir(dir);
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

/// Selector syntax used by a missing-file case.
#[derive(Clone, Copy)]
enum Selector {
    /// `VK_CONFIG_PATH` in the child environment.
    Environment,
    /// `--config-path` on the command line.
    Cli,
}

impl Selector {
    /// Apply this selector spelling to `cmd`.
    fn apply(self, cmd: &mut Command, path: &Path) {
        match self {
            Self::Environment => {
                cmd.env("VK_CONFIG_PATH", path);
            }
            Self::Cli => {
                cmd.arg("--config-path").arg(path);
            }
        }
    }
}

/// A sandbox with an automatic config and the missing selected path.
#[fixture]
fn missing_selector_case() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("create temp dir");
    capfs::write_file(&dir.path().join(".vk.toml"), "repo = \"automatic\"\n")
        .expect("write automatic config");
    let missing = dir.path().join("missing.toml");
    (dir, missing)
}

#[rstest]
#[case::environment(Selector::Environment)]
#[case::cli(Selector::Cli)]
fn missing_selected_config_file_fails_the_run(
    #[case] selector: Selector,
    missing_selector_case: (tempfile::TempDir, PathBuf),
) {
    let (dir, missing) = missing_selector_case;
    let mut cmd = isolated_vk(dir.path());
    selector.apply(&mut cmd, &missing);
    cmd.args(pr_arguments());

    cmd.assert().failure().stderr(
        predicate::str::contains("configuration error")
            .and(predicate::str::contains("missing.toml")),
    );
}

#[rstest]
#[case::personal(&["pr", "1"], true)]
#[case::context(&["context"], false)]
#[case::watch(&["watch", "https://github.com/o/r/pull/1"], false)]
fn personal_configuration_is_loaded_only_after_command_selection(
    #[case] arguments: &[&str],
    #[case] reads_personal_config: bool,
) {
    let dir = tempfile::tempdir().expect("create dispatch sandbox");
    let config = dir.path().join("broken.toml");
    capfs::write_file(&config, "not = [valid").expect("write invalid personal config");
    let mut command = isolated_vk(dir.path());
    command
        .env("VK_CONFIG_PATH", &config)
        .args(["--http-timeout", "3"])
        .args(arguments);
    let assertion = command.assert().code(2).stdout("");
    if reads_personal_config {
        assertion.stderr(
            predicate::str::contains("configuration error")
                .and(predicate::str::contains("broken.toml")),
        );
    } else {
        assertion.stderr(
            predicate::str::contains("require reply or a REST resolve message")
                .and(predicate::str::contains("configuration error").not()),
        );
    }
}
