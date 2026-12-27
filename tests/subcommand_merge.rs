//! Tests verifying configuration precedence for subcommands.
//!
//! These tests ensure configuration file values override defaults, are overridden
//! by environment variables, and finally by command-line arguments.

#[path = "support/env.rs"]
mod env_support;
#[path = "support/merge_cases/mod.rs"]
mod merge_cases;
#[path = "support/merge.rs"]
mod merge_support;
#[path = "support/subcommand.rs"]
mod sub_support;

use merge_cases::{
    MergeCase, MergeExpectation, MergeScenario, MergeSubcommand, case as merge_case,
};
use merge_support::to_owned_vec;
use rstest::rstest;
use sub_support::merge_with_sources;
use vk::cli_args::PrArgs;

fn assert_merge_case(case: MergeCase) -> anyhow::Result<()> {
    let MergeCase {
        config,
        env,
        expectation,
        ..
    } = case;

    match expectation {
        MergeExpectation::Pr {
            cli,
            expected_reference,
            expected_files,
            expected_show_outdated,
        } => {
            let merged = merge_with_sources(config, env, &cli)?;
            anyhow::ensure!(
                merged.reference.as_deref() == expected_reference,
                "unexpected merged.reference.as_deref() value: {:?}",
                merged.reference.as_deref()
            );
            anyhow::ensure!(
                merged.files == to_owned_vec(expected_files),
                "unexpected merged.files value: {:?}",
                merged.files
            );
            anyhow::ensure!(
                merged.show_outdated == expected_show_outdated,
                "unexpected merged.show_outdated value: {:?}",
                merged.show_outdated
            );
        }
        MergeExpectation::Issue {
            cli,
            expected_reference,
        } => {
            let merged = merge_with_sources(config, env, &cli)?;
            anyhow::ensure!(
                merged.reference.as_deref() == expected_reference,
                "unexpected merged.reference.as_deref() value: {:?}",
                merged.reference.as_deref()
            );
        }
        MergeExpectation::Resolve {
            cli,
            expected_reference,
            expected_message,
        } => {
            let merged = merge_with_sources(config, env, &cli)?;
            anyhow::ensure!(
                merged.reference == expected_reference,
                "unexpected merged.reference value: {:?}",
                merged.reference
            );
            anyhow::ensure!(
                merged.message.as_deref() == expected_message,
                "unexpected merged.message.as_deref() value: {:?}",
                merged.message.as_deref()
            );
        }
    }
    Ok(())
}

#[rstest]
#[case(MergeSubcommand::Pr, MergeScenario::CliOverEnv)]
#[case(MergeSubcommand::Pr, MergeScenario::EnvOverFile)]
#[case(MergeSubcommand::Pr, MergeScenario::FileOverDefaults)]
#[case(MergeSubcommand::Issue, MergeScenario::CliOverEnv)]
#[case(MergeSubcommand::Issue, MergeScenario::EnvOverFile)]
#[case(MergeSubcommand::Issue, MergeScenario::FileOverDefaults)]
#[case(MergeSubcommand::Resolve, MergeScenario::CliOverEnv)]
#[case(MergeSubcommand::Resolve, MergeScenario::EnvOverFile)]
#[case(MergeSubcommand::Resolve, MergeScenario::FileOverDefaults)]
fn test_configuration_precedence(
    #[case] subcommand: MergeSubcommand,
    #[case] scenario: MergeScenario,
) -> anyhow::Result<()> {
    let case = merge_case(subcommand, scenario);
    assert_merge_case(case)
}

#[rstest]
#[case::env_overrides_file(MergeScenario::EnvOverFile)]
#[case::cli_overrides_environment(MergeScenario::CliOverEnv)]
fn test_pr_load_and_merge_precedence(#[case] scenario: MergeScenario) -> anyhow::Result<()> {
    let case = merge_case(MergeSubcommand::Pr, scenario);
    assert_merge_case(case)
}

#[test]
fn aliased_show_outdated_spelling_loads_from_the_file() -> anyhow::Result<()> {
    let merged = merge_with_sources(
        "[cmds.pr]\ninclude_outdated = true\n",
        &[],
        &PrArgs::default(),
    )?;

    anyhow::ensure!(
        merged.show_outdated,
        "the accepted alias must populate show_outdated"
    );
    Ok(())
}
