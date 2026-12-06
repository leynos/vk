//! Tests for configuration loading.
//!
//! The loader is exercised through injected [`ortho_config::MapEnv`] sources
//! with a pinned working directory, so no test mutates process state. The
//! selector tests pin v0.12.0's fail-closed policy: a non-empty
//! `VK_CONFIG_PATH` must load even when an automatic candidate exists.

use super::{
    global_discovery_args_from_iter, load_global_args_without_cli_overrides_from_process_args,
};
use crate::cli_args::GlobalArgs;
use ortho_config::MapEnv;
use ortho_config::{EnvSource, ScanEnvSource};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    load_global_args_without_cli_overrides_from_process_args([OsString::from("vk")], &Arc::new(env))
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

/// Load the repository value from a selected file.
fn load_repository_from_file(file: &TestFile) -> Option<String> {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(dir.path(), file);
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);
    load_bare_vk(env).expect("load configuration").repo
}

/// Load a selected file and render the resulting configuration error.
#[cfg(feature = "yaml")]
fn load_error_from_file(file: &TestFile) -> String {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(dir.path(), file);
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);
    let err = load_bare_vk(env).expect_err("the selected file must fail the load");
    format!("{err}")
}

/// Format cases enabled by the active feature set.
fn format_cases() -> Vec<(TestFile, &'static str)> {
    #[cfg_attr(
        not(any(feature = "json5", feature = "yaml")),
        expect(unused_mut, reason = "no optional format case extends the base list")
    )]
    let mut cases = vec![(
        TestFile::new("config.toml", "repo = \"from-toml\"\n"),
        "from-toml",
    )];
    #[cfg(feature = "json5")]
    cases.extend([(
        TestFile::new(
            "config.json5",
            "{\n  // JSON5 permits comments and unquoted keys.\n  repo: \"from-json5\",\n}\n",
        ),
        "from-json5",
    )]);
    #[cfg(feature = "yaml")]
    cases.extend([(
        TestFile::new("config.yaml", "repo: from-yaml\n"),
        "from-yaml",
    )]);
    cases
}

fn setup_global_args_without_cli_overrides<I, F>(configure: F) -> (tempfile::TempDir, GlobalArgs)
where
    I: IntoIterator<Item = OsString>,
    F: FnOnce(&Path) -> I,
{
    let dir = tempfile::tempdir().expect("create config sandbox");
    let env = Arc::new(sandbox_env(dir.path()));
    let global =
        load_global_args_without_cli_overrides_from_process_args(configure(dir.path()), &env)
            .expect("load global args");
    (dir, global)
}

#[test]
fn load_global_args_without_cli_overrides_defaults_cleanly() {
    let (_sandbox, global) = setup_global_args_without_cli_overrides(|_| [OsString::from("vk")]);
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

    let global = load_global_args_without_cli_overrides_from_process_args(
        [
            OsString::from("vk"),
            OsString::from("--config-path"),
            cli_path.into_os_string(),
        ],
        &Arc::new(env),
    )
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

    let err = load_global_args_without_cli_overrides_from_process_args(
        [OsString::from("vk"), OsString::from("--config-path=")],
        &env,
    )
    .expect_err("an empty CLI selector must fail the load");
    let rendered = format!("{err}");
    assert!(
        rendered.contains("config-path") || rendered.contains("configuration path is empty"),
        "the empty CLI selector must produce a configuration error: {rendered}",
    );
}

#[test]
fn config_path_forms_survive_global_argument_extraction() {
    let filtered = global_discovery_args_from_iter([
        OsString::from("vk"),
        OsString::from("--config-path"),
        OsString::from("first.toml"),
        OsString::from("--config-path=second.toml"),
        OsString::from("pr"),
        OsString::from("1"),
    ]);

    assert_eq!(
        filtered,
        vec![
            OsString::from("vk"),
            OsString::from("--config-path"),
            OsString::from("first.toml"),
            OsString::from("--config-path=second.toml"),
        ],
        "both selector spellings must survive while subcommand tokens are dropped",
    );
}

#[test]
fn enabled_formats_load_the_repository() {
    for (file, expected) in format_cases() {
        assert_eq!(
            load_repository_from_file(&file).as_deref(),
            Some(expected),
            "{} must load through the application loader",
            file.name,
        );
    }
}

#[cfg(feature = "yaml")]
#[test]
fn yaml_1_2_keeps_yes_as_a_string() {
    assert_eq!(
        load_repository_from_file(&TestFile::new("config.yaml", "repo: yes\n")).as_deref(),
        Some("yes"),
        "YAML 1.2 must read `yes` as a string, not a boolean",
    );
}

#[cfg(feature = "yaml")]
#[test]
fn yaml_duplicate_keys_are_rejected() {
    let rendered = load_error_from_file(&TestFile::new("duplicate.yaml", "repo: one\nrepo: two\n"));
    assert!(
        rendered.contains("duplicate.yaml"),
        "the diagnostic must name the selected file: {rendered}",
    );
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
