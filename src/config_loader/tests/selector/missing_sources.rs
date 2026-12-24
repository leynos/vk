//! Missing-source coverage for the selector-aware subcommand loader.
//!
//! These tests pin the fallback to CLI values and defaults when a selected
//! configuration file carries no subcommand section and no relevant
//! `VK_CMDS_*` environment variables are present.

use super::{TestFile, sandbox_with};
use crate::cli_args::{IssueArgs, PrArgs, ResolveArgs};
use crate::config_loader::subcommand::load_subcommand_args_with_env;
use rstest::rstest;
use std::path::PathBuf;
use std::sync::Arc;

/// Valid selected configuration file carrying no subcommand settings.
const CONFIG_WITHOUT_SUBCOMMAND_SETTINGS: &str = "repo = \"owner/repo\"\n";

/// Write a selected file without subcommand settings and build its sandbox.
///
/// `sandbox_env` starts from an empty [`ortho_config::MapEnv`] and adds only
/// discovery roots, so every `VK_CMDS_*` variable is absent by construction.
fn sandbox_without_subcommand_settings() -> (tempfile::TempDir, Arc<ortho_config::MapEnv>, PathBuf)
{
    sandbox_with(&TestFile::new(
        "selected.toml",
        CONFIG_WITHOUT_SUBCOMMAND_SETTINGS,
    ))
}

#[test]
fn selected_file_without_subcommand_settings_keeps_pr_cli_values() {
    let (_dir, env, path) = sandbox_without_subcommand_settings();
    let cli = PrArgs {
        reference: Some("cli_ref".to_owned()),
        files: vec!["cli.txt".to_owned()],
        show_outdated: true,
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load selected pr configuration without env or file settings");

    assert_eq!(
        merged.reference.as_deref(),
        Some("cli_ref"),
        "the CLI reference must survive absent env and file settings",
    );
    assert_eq!(
        merged.files,
        vec!["cli.txt".to_owned()],
        "the CLI files must survive absent env and file settings",
    );
    assert!(
        merged.show_outdated,
        "the CLI show_outdated flag must survive absent env and file settings",
    );
}

#[test]
fn selected_file_without_subcommand_settings_uses_pr_cli_defaults() {
    let (_dir, env, path) = sandbox_without_subcommand_settings();
    let cli = PrArgs::default();

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load selected pr defaults without env or file settings");

    assert_eq!(
        merged.reference, None,
        "an absent env and file reference must leave the CLI default unset",
    );
    assert!(
        merged.files.is_empty(),
        "absent env and file files must leave the CLI default list empty: {:?}",
        merged.files,
    );
    assert!(
        !merged.show_outdated,
        "absent env and file settings must leave show_outdated disabled",
    );
}

#[test]
fn selected_file_without_subcommand_settings_keeps_issue_cli_reference() {
    let (_dir, env, path) = sandbox_without_subcommand_settings();
    let cli = IssueArgs {
        reference: Some("issue_ref".to_owned()),
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load selected issue configuration without env or file settings");

    assert_eq!(
        merged.reference.as_deref(),
        Some("issue_ref"),
        "the CLI reference must survive absent env and file settings",
    );
}

#[rstest]
#[case::keeps_cli_message(Some("cli message"), Some("cli message"))]
#[case::defaults_message_to_none(None, None)]
fn selected_file_without_subcommand_settings_preserves_resolve_message(
    #[case] cli_message: Option<&str>,
    #[case] expected_message: Option<&str>,
) {
    let (_dir, env, path) = sandbox_without_subcommand_settings();
    let cli = ResolveArgs {
        reference: "resolve_ref".to_owned(),
        message: cli_message.map(str::to_owned),
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load selected resolve configuration without env or file settings");

    assert_eq!(
        merged.reference, "resolve_ref",
        "the CLI reference must survive absent env and file settings",
    );
    assert_eq!(
        merged.message.as_deref(),
        expected_message,
        "the resolve message must match the CLI value when env and file settings are absent",
    );
}
