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
fn isolated_vk(dir: &Path) -> Result<Command, Box<dyn std::error::Error>> {
    let mut cmd = Command::cargo_bin("vk")?;
    cmd.env_clear()
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_CONFIG_DIRS", dir)
        .env("NO_COLOR", "1")
        .current_dir(dir);
    Ok(cmd)
}

/// Arguments that reach the local merge without needing a resolved PR.
fn pr_arguments() -> [&'static str; 4] {
    ["--repo", "foo/bar", "pr", "1"]
}

#[test]
fn invalid_config_file_reports_configuration_error() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    capfs::write_file(&dir.path().join(".vk.toml"), "repo = \"automatic\"\n")?;
    let path = dir.path().join("broken.toml");
    capfs::write_file(&path, "not = [valid")?;

    let mut cmd = isolated_vk(dir.path())?;
    cmd.env("VK_CONFIG_PATH", &path).args(pr_arguments());

    cmd.assert().failure().stderr(
        predicate::str::contains("configuration error")
            .and(predicate::str::contains("broken.toml")),
    );
    Ok(())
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
fn missing_selector_case() -> std::io::Result<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir()?;
    capfs::write_file(&dir.path().join(".vk.toml"), "repo = \"automatic\"\n")?;
    let missing = dir.path().join("missing.toml");
    Ok((dir, missing))
}

#[rstest]
#[case::environment(Selector::Environment)]
#[case::cli(Selector::Cli)]
fn missing_selected_config_file_fails_the_run(
    #[case] selector: Selector,
    missing_selector_case: std::io::Result<(tempfile::TempDir, PathBuf)>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (dir, missing) = missing_selector_case?;
    let mut cmd = isolated_vk(dir.path())?;
    selector.apply(&mut cmd, &missing);
    cmd.args(pr_arguments());

    cmd.assert().failure().stderr(
        predicate::str::contains("configuration error")
            .and(predicate::str::contains("missing.toml")),
    );
    Ok(())
}
