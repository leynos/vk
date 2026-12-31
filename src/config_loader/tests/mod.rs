//! Tests for configuration loading.
//!
//! The loader is exercised through injected [`ortho_config::MapEnv`] sources
//! with a pinned working directory, so no test mutates process state. The
//! selector tests pin v0.12.0's fail-closed policy: a non-empty
//! `VK_CONFIG_PATH` must load even when an automatic candidate exists.

use super::load_global_args_without_cli_overrides;
use crate::cli_args::GlobalArgs;
use clap::Parser;
use ortho_config::MapEnv;
use ortho_config::{EnvSource, ScanEnvSource};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod formats;
mod properties;
mod selector;

/// Environment variable that selects an explicit configuration file.
const EXPLICIT_CONFIG_PATH_ENV: &str = "VK_CONFIG_PATH";

/// Build an injected environment that points every discovery root at `dir`.
fn sandbox_env(dir: &Path) -> MapEnv {
    [
        "APPDATA",
        "LOCALAPPDATA",
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_CONFIG_DIRS",
    ]
    .into_iter()
    .fold(MapEnv::new().with_current_dir(dir), |env, key| {
        env.with_var(key, dir)
    })
}

/// Load the global arguments for a bare `vk` invocation from `env`.
fn load_bare_vk<E>(env: E) -> ortho_config::OrthoResult<GlobalArgs>
where
    E: EnvSource + ScanEnvSource + 'static,
{
    load_global_args_without_cli_overrides(None, &Arc::new(env))
}

/// A configuration file written for one test case.
struct TestFile {
    /// File name beneath the temporary sandbox.
    name: &'static str,
    /// File contents.
    content: &'static str,
}

impl TestFile {
    /// Pair a file name with its contents.
    const fn new(name: &'static str, content: &'static str) -> Self {
        Self { name, content }
    }
}

/// Write `file` under `dir` and return the file path.
fn write_file(dir: &Path, file: &TestFile) -> PathBuf {
    let path = dir.join(file.name);
    crate::fs_access::write_string(&path, file.content).expect("write configuration file");
    path
}

/// Load a bare `vk` invocation in a fresh sandbox whose selector is `selector`.
fn load_with_selector(selector: &str) -> GlobalArgs {
    let dir = tempfile::tempdir().expect("create config sandbox");
    write_file(
        dir.path(),
        &TestFile::new("rel.toml", "repo = \"from-relative\"\n"),
    );
    load_bare_vk(sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, selector))
        .expect("load global args")
}

fn setup_global_args_without_cli_overrides<I, F>(configure: F) -> (tempfile::TempDir, GlobalArgs)
where
    I: IntoIterator<Item = OsString>,
    F: FnOnce(&Path) -> I,
{
    let dir = tempfile::tempdir().expect("create config sandbox");
    let env = Arc::new(sandbox_env(dir.path()));
    let global = load_global_args_without_cli_overrides(
        crate::Cli::try_parse_from(configure(dir.path()))
            .expect("valid CLI")
            .config_path
            .as_deref(),
        &env,
    )
    .expect("load global args");
    (dir, global)
}

#[test]
fn load_global_args_without_cli_overrides_defaults_cleanly() {
    let (_sandbox, global) =
        setup_global_args_without_cli_overrides(|_| [OsString::from("vk"), OsString::from("pr")]);
    assert!(global.repo.is_none());
    assert!(global.github_token.is_none());
    assert!(global.transcript.is_none());
    assert!(global.http_timeout.is_none());
    assert!(global.connect_timeout.is_none());
}

#[test]
fn load_global_args_without_cli_overrides_honours_config_path_override() {
    let (_sandbox, global) = setup_global_args_without_cli_overrides(|sandbox| {
        let config_path = write_file(
            sandbox,
            &TestFile::new("override.toml", "repo = \"from-config-path\"\n"),
        );

        [
            OsString::from("vk"),
            OsString::from("--config-path"),
            config_path.into_os_string(),
            OsString::from("pr"),
            OsString::from("1"),
        ]
    });

    assert_eq!(global.repo.as_deref(), Some("from-config-path"));
}

#[test]
fn a_cli_selector_wins_over_an_environment_selector_when_both_load() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let env_path = write_file(
        dir.path(),
        &TestFile::new("env.toml", "repo = \"from-env\"\n"),
    );
    let cli_path = write_file(
        dir.path(),
        &TestFile::new("cli.toml", "repo = \"from-cli\"\n"),
    );
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &env_path);

    let global = load_global_args_without_cli_overrides(Some(&cli_path), &Arc::new(env))
        .expect("load global args");

    assert_eq!(
        global.repo.as_deref(),
        Some("from-cli"),
        "the command-line selector leads discovery and both files must load",
    );
}

#[test]
fn a_broken_explicit_config_is_reported_even_when_an_automatic_candidate_loads() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    write_file(
        dir.path(),
        &TestFile::new(".vk.toml", "repo = \"from-automatic\"\n"),
    );
    let broken = write_file(dir.path(), &TestFile::new("broken.toml", "not = [valid"));
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &broken);

    let err = load_bare_vk(env).expect_err("a broken explicit selector must fail the load");
    let rendered = format!("{err}");
    assert!(
        rendered.contains("broken.toml"),
        "the diagnostic must name the selected file: {rendered}",
    );
}

#[test]
fn a_missing_explicit_config_is_reported_even_when_an_automatic_candidate_loads() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    write_file(
        dir.path(),
        &TestFile::new(".vk.toml", "repo = \"from-automatic\"\n"),
    );
    let missing = dir.path().join("missing.toml");
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &missing);

    let err = load_bare_vk(env).expect_err("a missing explicit selector must fail the load");
    let rendered = format!("{err}");
    assert!(
        rendered.contains("missing.toml"),
        "the diagnostic must name the selected file: {rendered}",
    );
    assert!(
        rendered.contains("required configuration file not found"),
        "the diagnostic must explain that the selector is required: {rendered}",
    );
}

#[test]
fn an_explicit_selector_that_names_a_directory_fails_the_load() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    cap_std::fs::Dir::open_ambient_dir(dir.path(), cap_std::ambient_authority())
        .expect("open config sandbox")
        .create_dir("config.toml")
        .expect("create directory in place of a config file");
    let selected = dir.path().join("config.toml");
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &selected);

    let err = load_bare_vk(env).expect_err("a directory is not a readable configuration file");
    let rendered = format!("{err}");
    assert!(
        rendered.contains("config.toml"),
        "the diagnostic must name the selected path: {rendered}",
    );
}

#[test]
fn absent_or_empty_selectors_use_the_automatic_candidate() {
    for (selector, description) in [(None, "unset"), (Some(""), "empty")] {
        let dir = tempfile::tempdir().expect("create config sandbox");
        write_file(
            dir.path(),
            &TestFile::new(".vk.toml", "repo = \"from-automatic\"\n"),
        );
        let mut env = sandbox_env(dir.path());
        if let Some(value) = selector {
            env = env.with_var(EXPLICIT_CONFIG_PATH_ENV, value);
        }

        let global = load_bare_vk(env).expect("load automatic configuration");

        assert_eq!(
            global.repo.as_deref(),
            Some("from-automatic"),
            "an {description} selector must leave automatic discovery in charge",
        );
    }
}

#[test]
fn a_relative_explicit_config_path_loads_from_the_injected_directory() {
    assert_eq!(
        load_with_selector("rel.toml").repo.as_deref(),
        Some("from-relative"),
        "the relative selector must load from the injected directory",
    );
}

#[test]
fn a_relative_selector_fails_when_the_working_directory_is_unreadable() {
    let env = NoCurrentDir(MapEnv::new().with_var(EXPLICIT_CONFIG_PATH_ENV, "vk.toml"));

    let err = load_bare_vk(env)
        .expect_err("an unanchorable explicit selector must fail instead of being dropped");
    let rendered = format!("{err}");
    assert!(
        rendered.contains("cannot report a working directory"),
        "the diagnostic must explain why the selector cannot be read: {rendered}",
    );
}

/// A rooted path without a drive is anchored to the injected directory's drive.
#[cfg(windows)]
#[test]
fn a_drive_less_rooted_selector_is_anchored_to_the_injected_directory() {
    let env = MapEnv::new()
        .with_current_dir(r"C:\workspace")
        .with_var(EXPLICIT_CONFIG_PATH_ENV, r"\vk.toml");

    let err = load_bare_vk(env).expect_err("the anchored selector does not exist");
    let rendered = format!("{err}");
    assert!(
        rendered.contains(r"C:\vk.toml"),
        "the selector must resolve on the injected directory's drive: {rendered}",
    );
}

#[test]
fn an_empty_cli_selector_fails_closed() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let env = Arc::new(sandbox_env(dir.path()));

    let err = load_global_args_without_cli_overrides(Some(Path::new("")), &env)
        .expect_err("an empty CLI selector must fail the load");
    let rendered = format!("{err}");
    assert!(
        rendered.contains("config-path") || rendered.contains("configuration path is empty"),
        "the empty CLI selector must produce a configuration error: {rendered}",
    );
}

#[test]
fn literal_arguments_after_the_terminator_are_not_selectors() {
    let cli = crate::Cli::try_parse_from(["vk", "pr", "1", "--", "--config-path=missing.toml"])
        .expect("literal file filter");
    assert!(
        cli.config_path.is_none(),
        "a file filter cannot select configuration"
    );
}

#[cfg(unix)]
#[test]
fn joined_and_separate_selectors_preserve_non_unicode_paths() {
    use std::os::unix::ffi::OsStringExt;
    let dir = tempfile::tempdir().expect("create config sandbox");
    let env = Arc::new(sandbox_env(dir.path()));
    let name = OsString::from_vec(b"config-\xff.toml".to_vec());
    let path = dir.path().join(name).into_os_string();
    crate::fs_access::write_string(Path::new(&path), "repo = 'selected/repo'")
        .expect("write non-Unicode configuration file");
    let mut joined = OsString::from("--config-path=");
    joined.push(&path);
    for selector in [
        vec![joined.clone()],
        vec![OsString::from("--config-path"), path.clone()],
    ] {
        let args = [OsString::from("vk"), OsString::from("pr")]
            .into_iter()
            .chain(selector);
        let cli = crate::Cli::try_parse_from(args).expect("a non-Unicode path is valid");
        assert_eq!(
            super::discovery_args(cli.config_path.as_deref()),
            [OsString::from("vk"), joined.clone()],
            "preserve selector bytes"
        );
        let loaded = load_global_args_without_cli_overrides(cli.config_path.as_deref(), &env)
            .expect("load the selected non-Unicode path");
        assert_eq!(
            loaded.repo.as_deref(),
            Some("selected/repo"),
            "read the selected file"
        );
    }
}

/// An environment whose working directory cannot be read.
#[derive(Debug)]
struct NoCurrentDir(MapEnv);

impl EnvSource for NoCurrentDir {
    fn get(&self, key: &str) -> Option<OsString> {
        self.0.get(key)
    }

    fn current_dir(&self) -> std::io::Result<PathBuf> {
        Err(std::io::Error::from(std::io::ErrorKind::NotFound))
    }
}

impl ScanEnvSource for NoCurrentDir {
    fn scan(&self) -> Vec<(OsString, OsString)> {
        self.0.scan()
    }
}
