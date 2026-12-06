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

/// Write `content` to `name` under `dir` and return the file path.
fn write_file(dir: &Path, name: &str, content: &str) -> PathBuf {
    let path = dir.join(name);
    crate::fs_access::write_string(&path, content).expect("write configuration file");
    path
}

/// Load a bare `vk` invocation in a fresh sandbox whose selector is `selector`.
fn load_with_selector(selector: &str) -> GlobalArgs {
    let dir = tempfile::tempdir().expect("create config sandbox");
    write_file(dir.path(), "rel.toml", "repo = \"from-relative\"\n");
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
        let config_path = sandbox.join("override.toml");
        crate::fs_access::write_string(&config_path, "repo = \"from-config-path\"\n")
            .expect("write config");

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
    let env_path = write_file(dir.path(), "env.toml", "repo = \"from-env\"\n");
    let cli_path = write_file(dir.path(), "cli.toml", "repo = \"from-cli\"\n");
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
    write_file(dir.path(), ".vk.toml", "repo = \"from-automatic\"\n");
    let broken = write_file(dir.path(), "broken.toml", "not = [valid");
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
    write_file(dir.path(), ".vk.toml", "repo = \"from-automatic\"\n");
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
    let selected = dir.path().join("config.toml");
    std::fs::create_dir(&selected).expect("create directory in place of a config file");
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &selected);

    let err = load_bare_vk(env).expect_err("a directory is not a readable configuration file");
    let rendered = format!("{err}");
    assert!(
        rendered.contains("config.toml"),
        "the diagnostic must name the selected path: {rendered}",
    );
}

#[test]
fn an_unset_selector_uses_the_automatic_candidate() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    write_file(dir.path(), ".vk.toml", "repo = \"from-automatic\"\n");

    let global = load_bare_vk(sandbox_env(dir.path())).expect("load automatic configuration");

    assert_eq!(
        global.repo.as_deref(),
        Some("from-automatic"),
        "an unset selector must leave automatic discovery in charge",
    );
}

#[test]
fn an_empty_selector_uses_the_automatic_candidate() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    write_file(dir.path(), ".vk.toml", "repo = \"from-automatic\"\n");
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, "");

    let global = load_bare_vk(env).expect("load automatic configuration");

    assert_eq!(
        global.repo.as_deref(),
        Some("from-automatic"),
        "an empty selector must select nothing",
    );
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
fn a_toml_selector_loads_the_repository() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(dir.path(), "config.toml", "repo = \"from-toml\"\n");
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);

    let global = load_bare_vk(env).expect("load TOML configuration");

    assert_eq!(
        global.repo.as_deref(),
        Some("from-toml"),
        "TOML must load through the application loader",
    );
}

#[cfg(feature = "json5")]
#[test]
fn a_json5_selector_loads_the_repository() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(
        dir.path(),
        "config.json5",
        "{\n  // JSON5 permits comments and unquoted keys.\n  repo: \"from-json5\",\n}\n",
    );
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);

    let global = load_bare_vk(env).expect("load JSON5 configuration");

    assert_eq!(
        global.repo.as_deref(),
        Some("from-json5"),
        "JSON5 must load through the application loader",
    );
}

#[cfg(feature = "yaml")]
#[test]
fn a_yaml_selector_loads_the_repository() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(dir.path(), "config.yaml", "repo: from-yaml\n");
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);

    let global = load_bare_vk(env).expect("load YAML configuration");

    assert_eq!(
        global.repo.as_deref(),
        Some("from-yaml"),
        "YAML must load through the application loader",
    );
}

#[cfg(feature = "yaml")]
#[test]
fn yaml_1_2_keeps_yes_as_a_string() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(dir.path(), "config.yaml", "repo: yes\n");
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);

    let global = load_bare_vk(env).expect("load YAML 1.2 configuration");

    assert_eq!(
        global.repo.as_deref(),
        Some("yes"),
        "YAML 1.2 must read `yes` as a string, not a boolean",
    );
}

#[cfg(feature = "yaml")]
#[test]
fn yaml_duplicate_keys_are_rejected() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(dir.path(), "duplicate.yaml", "repo: one\nrepo: two\n");
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);

    let err = load_bare_vk(env).expect_err("duplicate YAML keys must fail the load");
    let rendered = format!("{err}");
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
