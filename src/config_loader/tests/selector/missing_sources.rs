//! Missing-source coverage for the selector-aware subcommand loader.
//!
//! These tests pin the fallback to CLI values and defaults when a selected
//! configuration file carries no subcommand section and no relevant
//! `VK_CMDS_*` environment variables are present.

use super::{TestFile, sandbox_with};
use crate::cli_args::{IssueArgs, PrArgs, ResolveArgs};
use crate::config_loader::subcommand::load_subcommand_args_with_env;
use proptest::prelude::*;
use rstest::rstest;
use std::path::PathBuf;
use std::sync::Arc;

/// Valid selected configuration file carrying no subcommand settings.
const CONFIG_WITHOUT_SUBCOMMAND_SETTINGS: &str = "repo = \"owner/repo\"\n";

/// Valid pull request reference accepted by the command handlers.
const PR_REFERENCE: &str = "https://github.com/owner/repo/pull/42";

/// Valid issue reference accepted by the command handlers.
const ISSUE_REFERENCE: &str = "https://github.com/owner/repo/issues/42";

/// Valid review discussion reference accepted by the command handlers.
const RESOLVE_REFERENCE: &str = "https://github.com/owner/repo/pull/42#discussion_r99";

/// Write a selected file without subcommand settings and build its sandbox.
///
/// `sandbox_env` starts from an empty [`ortho_config::MapEnv`] and adds only
/// discovery roots, so every `VK_CMDS_*` variable is absent by construction.
fn sandbox_without_subcommand_settings()
-> Result<(tempfile::TempDir, Arc<ortho_config::MapEnv>, PathBuf), Box<dyn std::error::Error>> {
    sandbox_with(&TestFile::new(
        "selected.toml",
        CONFIG_WITHOUT_SUBCOMMAND_SETTINGS,
    ))
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn selected_file_without_subcommand_settings_keeps_pr_cli_values()
-> Result<(), Box<dyn std::error::Error>> {
    let (_dir, env, path) = sandbox_without_subcommand_settings()?;
    let cli = PrArgs {
        reference: Some(PR_REFERENCE.to_owned()),
        files: vec!["cli.txt".to_owned()],
        show_outdated: true,
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load selected pr configuration without env or file settings");

    assert_eq!(
        merged.reference.as_deref(),
        Some(PR_REFERENCE),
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
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn selected_file_without_subcommand_settings_uses_pr_cli_defaults()
-> Result<(), Box<dyn std::error::Error>> {
    let (_dir, env, path) = sandbox_without_subcommand_settings()?;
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
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn selected_file_without_subcommand_settings_keeps_issue_cli_reference()
-> Result<(), Box<dyn std::error::Error>> {
    let (_dir, env, path) = sandbox_without_subcommand_settings()?;
    let cli = IssueArgs {
        reference: Some(ISSUE_REFERENCE.to_owned()),
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load selected issue configuration without env or file settings");

    assert_eq!(
        merged.reference.as_deref(),
        Some(ISSUE_REFERENCE),
        "the CLI reference must survive absent env and file settings",
    );
    Ok(())
}

#[rstest]
#[case::keeps_cli_message(Some("cli message"), Some("cli message"))]
#[case::defaults_message_to_none(None, None)]
fn selected_file_without_subcommand_settings_preserves_resolve_message(
    #[case] cli_message: Option<&str>,
    #[case] expected_message: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, env, path) = sandbox_without_subcommand_settings()?;
    let cli = ResolveArgs {
        reference: RESOLVE_REFERENCE.to_owned(),
        message: cli_message.map(str::to_owned),
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), env)
        .expect("load selected resolve configuration without env or file settings");

    assert_resolve_selection(&merged, expected_message);
    Ok(())
}

/// Check the decoded values independently of fixture setup.
fn assert_resolve_selection(merged: &ResolveArgs, expected_message: Option<&str>) {
    assert_eq!(
        merged.reference, RESOLVE_REFERENCE,
        "the CLI reference must survive absent env and file settings",
    );
    assert_eq!(
        merged.message.as_deref(),
        expected_message,
        "the resolve message must match the CLI value when env and file settings are absent",
    );
}

proptest! {
    #[test]
    fn selected_file_preserves_cli_values_when_sources_are_absent(
        pr_reference in prop::option::of(
            (1u32..=9999).prop_map(|number| {
                format!("https://github.com/owner/repo/pull/{number}")
            })
        ),
        pr_files in prop::collection::vec("[a-z0-9_.-]{1,16}", 0..4),
        pr_show_outdated in any::<bool>(),
        issue_reference in (1u32..=9999).prop_map(|number| {
            format!("https://github.com/owner/repo/issues/{number}")
        }),
        resolve_reference in (1u32..=9999, 1u32..=9999).prop_map(|(pr, comment)| {
            format!("https://github.com/owner/repo/pull/{pr}#discussion_r{comment}")
        }),
        resolve_message in prop::option::of("[ -~]{0,24}"),
    ) {
        let (_dir, env, path) = sandbox_without_subcommand_settings().map_err(|error| TestCaseError::fail(error.to_string()))?;
        let pr = PrArgs {
            reference: pr_reference.clone(),
            files: pr_files.clone(),
            show_outdated: pr_show_outdated,
        };
        let merged_pr =
            load_subcommand_args_with_env(&pr, Some(path.as_path()), Arc::clone(&env))
                .expect("load selected pr configuration without env or file settings");
        prop_assert_eq!(merged_pr.reference, pr_reference);
        prop_assert_eq!(merged_pr.files, pr_files);
        prop_assert_eq!(merged_pr.show_outdated, pr_show_outdated);

        let issue = IssueArgs {
            reference: Some(issue_reference.clone()),
        };
        let merged_issue =
            load_subcommand_args_with_env(&issue, Some(path.as_path()), Arc::clone(&env))
                .expect("load selected issue configuration without env or file settings");
        prop_assert_eq!(merged_issue.reference, Some(issue_reference));

        let resolve = ResolveArgs {
            reference: resolve_reference.clone(),
            message: resolve_message.clone(),
        };
        let merged_resolve =
            load_subcommand_args_with_env(&resolve, Some(path.as_path()), Arc::clone(&env))
                .expect("load selected resolve configuration without env or file settings");
        prop_assert_eq!(merged_resolve.reference, resolve_reference);
        prop_assert_eq!(merged_resolve.message, resolve_message);
    }
}
