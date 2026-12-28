//! Behavioural coverage for CLI argument merging helpers.

#[path = "support/merge_cases/mod.rs"]
mod merge_cases;
#[path = "support/merge.rs"]
mod merge_support;
#[path = "support/env.rs"]
mod support;

use merge_cases::{
    MergeCase, MergeExpectation, MergeScenario, MergeSubcommand, case as merge_case,
};
use merge_support::to_owned_vec;
use ortho_config::SubcmdConfigMerge;
#[path = "cli_args_merge/properties.rs"]
mod properties;
use rstest::rstest;
use std::sync::Arc;
use support::MergeEnv;
use vk::cli_args::{IssueArgs, PrArgs, ResolveArgs};

/// Valid configuration file carrying no subcommand settings.
const CONFIG_WITHOUT_SUBCOMMAND_SETTINGS: &str = "repo = \"owner/repo\"\n";

/// Valid pull request reference accepted by the command handlers.
const PR_REFERENCE: &str = "https://github.com/owner/repo/pull/42";

/// Valid issue reference accepted by the command handlers.
const ISSUE_REFERENCE: &str = "https://github.com/owner/repo/issues/42";

/// Valid review discussion reference accepted by the command handlers.
const RESOLVE_REFERENCE: &str = "https://github.com/owner/repo/pull/42#discussion_r99";

/// Environment assignments that leave every `pr` variable absent.
const ABSENT_PR_ENV: &[(&str, Option<&str>)] = &[
    ("VK_CMDS_PR_REFERENCE", None),
    ("VK_CMDS_PR_FILES", None),
    ("VK_CMDS_PR_SHOW_OUTDATED", None),
];

/// Environment assignments that leave the `issue` reference absent.
const ABSENT_ISSUE_ENV: &[(&str, Option<&str>)] = &[("VK_CMDS_ISSUE_REFERENCE", None)];

/// Environment assignments that leave every `resolve` variable absent.
const ABSENT_RESOLVE_ENV: &[(&str, Option<&str>)] = &[
    ("VK_CMDS_RESOLVE_REFERENCE", None),
    ("VK_CMDS_RESOLVE_MESSAGE", None),
];

/// Run `assertions` against the case's expectation and injected environment.
fn with_case_environment(
    case: MergeCase,
    assertions: impl FnOnce(MergeExpectation, Arc<ortho_config::MapEnv>) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let MergeCase {
        config,
        env,
        expectation,
        ..
    } = case;

    let merge_env = MergeEnv::new(config, env)?;

    assertions(expectation, merge_env.env())
}

#[test]
fn env_overrides_false_cli_show_outdated_flag() -> anyhow::Result<()> {
    let case = merge_case(MergeSubcommand::Pr, MergeScenario::EnvOverFile);
    with_case_environment(case, |expectation, env| {
        match expectation {
            MergeExpectation::Pr {
                cli,
                expected_show_outdated,
                ..
            } => {
                anyhow::ensure!(
                    !cli.show_outdated,
                    "precondition: CLI defaults should leave show_outdated unset"
                );

                let merged = cli.load_and_merge_with_env(env).expect("merge pr args");
                anyhow::ensure!(
                    expected_show_outdated,
                    "env_over_file scenario should enable show_outdated"
                );
                anyhow::ensure!(
                    merged.show_outdated == expected_show_outdated,
                    "unexpected merged.show_outdated value: {:?}",
                    merged.show_outdated
                );
            }
            other => anyhow::bail!("expected PR merge expectation, found {other:?}"),
        }
        Ok(())
    })
}

/// Check the merged PR options against the chosen precedence case.
fn check_pr_merge(
    merged: &PrArgs,
    expected_reference: Option<&str>,
    expected_files: &[&str],
    expected_show_outdated: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        merged.reference.as_deref() == expected_reference,
        "unexpected merged reference"
    );
    anyhow::ensure!(
        merged.files == to_owned_vec(expected_files),
        "unexpected merged files"
    );
    anyhow::ensure!(
        merged.show_outdated == expected_show_outdated,
        "unexpected merged show_outdated"
    );
    Ok(())
}

fn assert_cli_merge(case: MergeCase) -> anyhow::Result<()> {
    with_case_environment(case, |expectation, env| {
        match expectation {
            MergeExpectation::Pr {
                cli,
                expected_reference,
                expected_files,
                expected_show_outdated,
            } => {
                let snapshot = cli.clone();
                let merged = cli.load_and_merge_with_env(env).expect("merge pr args");
                anyhow::ensure!(
                    cli.reference == snapshot.reference,
                    "merge changed CLI reference"
                );
                anyhow::ensure!(cli.files == snapshot.files, "merge changed CLI files");
                anyhow::ensure!(
                    cli.show_outdated == snapshot.show_outdated,
                    "merge changed CLI show_outdated"
                );
                check_pr_merge(
                    &merged,
                    expected_reference,
                    expected_files,
                    expected_show_outdated,
                )?;
            }
            MergeExpectation::Issue {
                cli,
                expected_reference,
            } => {
                let snapshot = cli.clone();
                let merged = cli.load_and_merge_with_env(env).expect("merge issue args");
                anyhow::ensure!(
                    cli.reference == snapshot.reference,
                    "merge changed CLI reference"
                );
                anyhow::ensure!(
                    merged.reference.as_deref() == expected_reference,
                    "unexpected merged reference"
                );
            }
            MergeExpectation::Resolve {
                cli,
                expected_reference,
                expected_message,
            } => {
                let snapshot = cli.clone();
                let merged = cli
                    .load_and_merge_with_env(env)
                    .expect("merge resolve args");
                anyhow::ensure!(
                    cli.reference == snapshot.reference,
                    "merge changed CLI reference"
                );
                anyhow::ensure!(cli.message == snapshot.message, "merge changed CLI message");
                anyhow::ensure!(
                    merged.reference == expected_reference,
                    "unexpected merged reference"
                );
                anyhow::ensure!(
                    merged.message.as_deref() == expected_message,
                    "unexpected merged message"
                );
            }
        }
        Ok(())
    })
}

#[rstest]
#[case::pr_cli_over_env(merge_case(MergeSubcommand::Pr, MergeScenario::CliOverEnv))]
#[case::pr_env_over_file(merge_case(MergeSubcommand::Pr, MergeScenario::EnvOverFile))]
#[case::pr_file_over_defaults(merge_case(MergeSubcommand::Pr, MergeScenario::FileOverDefaults))]
#[case::issue_cli_over_env(merge_case(MergeSubcommand::Issue, MergeScenario::CliOverEnv))]
#[case::issue_env_over_file(merge_case(MergeSubcommand::Issue, MergeScenario::EnvOverFile))]
#[case::issue_file_over_defaults(merge_case(
    MergeSubcommand::Issue,
    MergeScenario::FileOverDefaults
))]
#[case::resolve_cli_over_env(merge_case(MergeSubcommand::Resolve, MergeScenario::CliOverEnv))]
#[case::resolve_env_over_file(merge_case(MergeSubcommand::Resolve, MergeScenario::EnvOverFile))]
#[case::resolve_file_over_defaults(merge_case(
    MergeSubcommand::Resolve,
    MergeScenario::FileOverDefaults
))]
fn merge_respects_precedence_and_preserves_cli(#[case] case: MergeCase) -> anyhow::Result<()> {
    assert_cli_merge(case)
}

#[test]
fn pr_merge_without_env_or_file_settings_keeps_cli_values() -> anyhow::Result<()> {
    let env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_PR_ENV)?;
    let cli = PrArgs {
        reference: Some(PR_REFERENCE.to_owned()),
        files: vec!["cli.txt".to_owned()],
        show_outdated: true,
    };

    let merged = cli
        .load_and_merge_with_env(env.env())
        .expect("merge pr args without env or file settings");

    anyhow::ensure!(
        merged.reference.as_deref() == Some(PR_REFERENCE),
        "the CLI reference must survive absent env and file settings"
    );
    anyhow::ensure!(
        merged.files == vec!["cli.txt".to_owned()],
        "the CLI files must survive absent env and file settings"
    );
    anyhow::ensure!(
        merged.show_outdated,
        "the CLI show_outdated flag must survive absent env and file settings"
    );
    Ok(())
}

#[test]
fn pr_merge_without_env_or_file_settings_uses_cli_defaults() -> anyhow::Result<()> {
    let env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_PR_ENV)?;
    let cli = PrArgs::default();

    let merged = cli
        .load_and_merge_with_env(env.env())
        .expect("merge pr defaults without env or file settings");

    anyhow::ensure!(
        merged.reference.is_none(),
        "an absent env and file reference must leave the CLI default unset"
    );
    anyhow::ensure!(
        merged.files.is_empty(),
        "absent env and file files must leave the CLI default list empty: {:?}",
        merged.files
    );
    anyhow::ensure!(
        !merged.show_outdated,
        "absent env and file settings must leave show_outdated disabled"
    );
    Ok(())
}

#[test]
fn issue_merge_without_env_or_file_settings_keeps_cli_reference() -> anyhow::Result<()> {
    let env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_ISSUE_ENV)?;
    let cli = IssueArgs {
        reference: Some(ISSUE_REFERENCE.to_owned()),
    };

    let merged = cli
        .load_and_merge_with_env(env.env())
        .expect("merge issue args without env or file settings");

    anyhow::ensure!(
        merged.reference.as_deref() == Some(ISSUE_REFERENCE),
        "the CLI reference must survive absent env and file settings"
    );
    Ok(())
}

#[rstest]
#[case::keeps_cli_message(Some("cli message"), Some("cli message"))]
#[case::defaults_message_to_none(None, None)]
fn resolve_merge_without_env_or_file_settings_preserves_message(
    #[case] cli_message: Option<&str>,
    #[case] expected_message: Option<&str>,
) -> anyhow::Result<()> {
    let env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_RESOLVE_ENV)?;
    let cli = ResolveArgs {
        reference: RESOLVE_REFERENCE.to_owned(),
        message: cli_message.map(str::to_owned),
    };

    let merged = cli
        .load_and_merge_with_env(env.env())
        .expect("merge resolve args without env or file settings");

    anyhow::ensure!(
        merged.reference == RESOLVE_REFERENCE,
        "the CLI reference must survive absent env and file settings"
    );
    anyhow::ensure!(
        merged.message.as_deref() == expected_message,
        "the resolve message must match the CLI value when env and file settings are absent"
    );
    Ok(())
}
