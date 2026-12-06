//! Tests for explicit-selector subcommand configuration.
//!
//! A selector names one file chain for the whole configuration document. These
//! tests pin the selected file's `[cmds.<name>]` layers, their precedence
//! against environment and CLI values, and the selector's own resolution.

use super::{NoCurrentDir, TestFile, sandbox_env, write_file};
use crate::cli_args::PrArgs;
use crate::config_loader::subcommand::{
    load_subcommand_args_with_env, selected_config_path_with_env,
};
use ortho_config::{EnvSource, OrthoResult, ScanEnvSource};
use std::path::Path;
use std::sync::Arc;

/// Load `PrArgs` from `selected` using `env`.
fn load_pr<E>(env: Arc<E>, selected: Option<&Path>) -> OrthoResult<PrArgs>
where
    E: EnvSource + ScanEnvSource + 'static,
{
    load_subcommand_args_with_env(&PrArgs::default(), selected, env)
}

/// Write `file` and return a sandbox environment plus the file path.
fn sandbox_with(
    file: &TestFile,
) -> (
    tempfile::TempDir,
    Arc<ortho_config::MapEnv>,
    std::path::PathBuf,
) {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(dir.path(), file);
    let env = Arc::new(sandbox_env(dir.path()));
    (dir, env, path)
}

#[test]
fn selected_subcommand_section_loads_from_an_explicit_file() {
    let (_dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\nshow_outdated = true\nreference = \"from-file\"\n",
    ));

    let merged = load_pr(env, Some(&path)).expect("load selected subcommand values");

    assert!(
        merged.show_outdated,
        "the selected file's subcommand section must set show_outdated",
    );
    assert_eq!(
        merged.reference.as_deref(),
        Some("from-file"),
        "the selected file's subcommand section must set reference",
    );
}

#[test]
fn selected_subcommand_section_replaces_conflicting_automatic_files() {
    let (dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\nshow_outdated = true\n",
    ));
    write_file(
        dir.path(),
        &TestFile::new(".vk.toml", "[cmds.pr]\nshow_outdated = \"later\"\n"),
    );

    let merged =
        load_pr(env, Some(&path)).expect("a conflicting automatic file must not be deserialized");

    assert!(
        merged.show_outdated,
        "the selector must replace automatic subcommand discovery",
    );
}

#[test]
fn environment_value_overrides_the_selected_file() {
    let (_dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\nshow_outdated = true\n",
    ));
    let env = Arc::new((*env).clone().with_var("VK_CMDS_PR_SHOW_OUTDATED", "false"));

    let merged = load_pr(env, Some(&path)).expect("load merged subcommand values");

    assert!(
        !merged.show_outdated,
        "the environment layer must override the selected file",
    );
}

#[test]
fn cli_value_overrides_the_selected_file() {
    let (_dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\nreference = \"from-file\"\n",
    ));
    let cli = PrArgs {
        reference: Some("from-cli".to_owned()),
        ..PrArgs::default()
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load merged subcommand values");

    assert_eq!(
        merged.reference.as_deref(),
        Some("from-cli"),
        "the CLI layer must override the selected file",
    );
}

#[test]
fn alias_in_the_selected_file_sets_the_canonical_field() {
    let (_dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\ninclude_outdated = true\n",
    ));

    let merged = load_pr(env, Some(&path)).expect("load aliased subcommand value");

    assert!(
        merged.show_outdated,
        "the accepted alias must populate show_outdated",
    );
}

#[test]
fn cli_file_filters_replace_the_selected_file_list() {
    let (_dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\nfiles = [\"configured.txt\"]\n",
    ));
    let cli = PrArgs {
        files: vec!["from-cli.txt".to_owned()],
        ..PrArgs::default()
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load subcommand values with a CLI file filter");

    assert_eq!(
        merged.files,
        vec!["from-cli.txt".to_owned()],
        "a CLI file filter must replace the configured file list",
    );
}

#[test]
fn environment_file_filters_replace_the_selected_file_list() {
    let (_dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\nfiles = [\"configured.txt\"]\n",
    ));
    let env = Arc::new(
        (*env)
            .clone()
            .with_var("VK_CMDS_PR_FILES", r#"["from-env.txt"]"#),
    );

    let merged = load_pr(env, Some(&path)).expect("load subcommand values with an env filter");

    assert_eq!(
        merged.files,
        vec!["from-env.txt".to_owned()],
        "an environment file filter must replace the configured file list",
    );
}

#[test]
fn selected_file_filters_survive_without_a_cli_filter() {
    let (_dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\nfiles = [\"configured.txt\"]\n",
    ));

    let merged = load_pr(env, Some(&path)).expect("load configured file filters");

    assert_eq!(
        merged.files,
        vec!["configured.txt".to_owned()],
        "configured file filters must apply when the CLI supplies none",
    );
}

#[test]
fn selected_extends_chain_appends_vectors() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    write_file(
        dir.path(),
        &TestFile::new("base.toml", "[cmds.pr]\nfiles = [\"base\"]\n"),
    );
    let child = write_file(
        dir.path(),
        &TestFile::new(
            "child.toml",
            "extends = \"base.toml\"\n[cmds.pr]\nfiles = [\"child\"]\n",
        ),
    );
    let env = Arc::new(sandbox_env(dir.path()));

    let merged = load_pr(env, Some(&child)).expect("load selected extends chain");

    assert_eq!(
        merged.files,
        vec!["base".to_owned(), "child".to_owned()],
        "the selected chain must append lower layers first",
    );
}

#[test]
fn selected_file_without_a_subcommand_section_uses_environment_values() {
    let (_dir, env, path) =
        sandbox_with(&TestFile::new("selected.toml", "repo = \"owner/repo\"\n"));
    let env = Arc::new((*env).clone().with_var("VK_CMDS_PR_REFERENCE", "from-env"));

    let merged = load_pr(env, Some(&path)).expect("load environment subcommand value");

    assert_eq!(
        merged.reference.as_deref(),
        Some("from-env"),
        "an absent subcommand section must leave environment values in charge",
    );
}

#[test]
fn environment_selector_names_the_selected_file() {
    let (_dir, env, path) = sandbox_with(&TestFile::new(
        "selected.toml",
        "[cmds.pr]\nshow_outdated = true\n",
    ));
    let env = Arc::new((*env).clone().with_var("VK_CONFIG_PATH", &path));

    let selected = selected_config_path_with_env(None, env.as_ref())
        .expect("resolve the environment selector");
    let merged = load_pr(env, selected.as_deref()).expect("load the environment-selected file");

    assert_eq!(selected.as_deref(), Some(path.as_path()));
    assert!(
        merged.show_outdated,
        "the environment selector must select subcommand values",
    );
}

#[test]
fn cli_selector_wins_over_the_environment_selector() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let env_path = write_file(
        dir.path(),
        &TestFile::new("env.toml", "repo = \"from-env\"\n"),
    );
    let cli_path = write_file(
        dir.path(),
        &TestFile::new("cli.toml", "repo = \"from-cli\"\n"),
    );
    let env = sandbox_env(dir.path()).with_var("VK_CONFIG_PATH", &env_path);

    let selected = selected_config_path_with_env(Some(&cli_path), &env)
        .expect("resolve the command-line selector");

    assert_eq!(
        selected.as_deref(),
        Some(cli_path.as_path()),
        "the command-line selector must lead discovery",
    );
}

#[test]
fn empty_environment_selector_selects_nothing() {
    let env = ortho_config::MapEnv::new().with_var("VK_CONFIG_PATH", "");

    let selected = selected_config_path_with_env(None, &env)
        .expect("an empty environment selector is not an error");

    assert_eq!(
        selected, None,
        "an empty environment selector selects nothing"
    );
}

#[test]
fn empty_cli_selector_is_rejected() {
    let error = selected_config_path_with_env(Some(Path::new("")), &ortho_config::MapEnv::new())
        .expect_err("an empty command-line selector must fail");

    assert!(
        format!("{error}").contains("configuration path is empty"),
        "the diagnostic must explain the empty selector: {error}",
    );
}

#[test]
fn relative_selector_is_anchored_to_the_injected_directory() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    write_file(
        dir.path(),
        &TestFile::new("relative.toml", "[cmds.pr]\nshow_outdated = true\n"),
    );
    let env = sandbox_env(dir.path());

    let selected = selected_config_path_with_env(Some(Path::new("relative.toml")), &env)
        .expect("resolve the relative selector");

    assert_eq!(
        selected.as_deref(),
        Some(dir.path().join("relative.toml").as_path()),
        "the relative selector must be anchored to the injected directory",
    );
}

#[test]
fn unanchorable_selector_is_reported() {
    let env = NoCurrentDir(ortho_config::MapEnv::new().with_var("VK_CONFIG_PATH", "relative.toml"));

    let error =
        selected_config_path_with_env(None, &env).expect_err("an unanchorable selector must fail");

    assert!(
        format!("{error}").contains("cannot report a working directory"),
        "the diagnostic must explain why the selector cannot be read: {error}",
    );
}

#[test]
fn missing_selected_file_is_reported() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let env = Arc::new(sandbox_env(dir.path()));
    let missing = dir.path().join("missing.toml");

    let error = load_pr(env, Some(&missing)).expect_err("a missing selected file must fail");

    let rendered = format!("{error}");
    assert!(
        rendered.contains("missing.toml"),
        "the diagnostic must name the selected file: {rendered}",
    );
    assert!(
        rendered.contains("required configuration file not found"),
        "the diagnostic must explain that the selector is required: {rendered}",
    );
}

/// A relative environment selector loads a subcommand on the injected drive.
#[cfg(windows)]
#[test]
fn a_relative_environment_selector_loads_a_subcommand() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(
        dir.path(),
        &TestFile::new("selected.toml", "[cmds.pr]\nshow_outdated = true\n"),
    );
    let env = sandbox_env(dir.path()).with_var("VK_CONFIG_PATH", "selected.toml");

    let selected =
        selected_config_path_with_env(None, &env).expect("anchor the environment selector");
    assert_eq!(
        selected.as_deref(),
        Some(path.as_path()),
        "the environment selector must resolve on the injected drive",
    );

    let merged = load_pr(Arc::new(env), selected.as_deref())
        .expect("load the environment-selected subcommand");
    assert!(
        merged.show_outdated,
        "the selected environment file must supply subcommand values",
    );
}

/// A relative CLI selector loads a subcommand on the injected drive.
#[cfg(windows)]
#[test]
fn a_relative_cli_selector_loads_a_subcommand() {
    let dir = tempfile::tempdir().expect("create config sandbox");
    let path = write_file(
        dir.path(),
        &TestFile::new("selected.toml", "[cmds.pr]\nshow_outdated = true\n"),
    );
    let env = sandbox_env(dir.path());

    let selected = selected_config_path_with_env(Some(Path::new("selected.toml")), &env)
        .expect("anchor the CLI selector");
    assert_eq!(
        selected.as_deref(),
        Some(path.as_path()),
        "the CLI selector must resolve on the injected drive",
    );

    let merged =
        load_pr(Arc::new(env), selected.as_deref()).expect("load the CLI-selected subcommand");
    assert!(
        merged.show_outdated,
        "the selected CLI file must supply subcommand values",
    );
}
