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
use rstest::rstest;
use std::sync::Arc;
use support::MergeEnv;
use vk::cli_args::{IssueArgs, PrArgs, ResolveArgs};

/// Valid configuration file carrying no subcommand settings.
const CONFIG_WITHOUT_SUBCOMMAND_SETTINGS: &str = "repo = \"owner/repo\"\n";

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
    assertions: impl FnOnce(MergeExpectation, Arc<ortho_config::MapEnv>),
) {
    let MergeCase {
        config,
        env,
        expectation,
        ..
    } = case;

    let merge_env = MergeEnv::new(config, env);

    assertions(expectation, merge_env.env());
}

#[test]
fn env_overrides_false_cli_show_outdated_flag() {
    let case = merge_case(MergeSubcommand::Pr, MergeScenario::EnvOverFile);
    with_case_environment(case, |expectation, env| match expectation {
        MergeExpectation::Pr {
            cli,
            expected_show_outdated,
            ..
        } => {
            assert!(
                !cli.show_outdated,
                "precondition: CLI defaults should leave show_outdated unset"
            );

            let merged = cli.load_and_merge_with_env(env).expect("merge pr args");
            assert!(
                expected_show_outdated,
                "env_over_file scenario should enable show_outdated"
            );
            assert_eq!(merged.show_outdated, expected_show_outdated);
        }
        other => panic!("expected PR merge expectation, found {other:?}"),
    });
}

fn assert_cli_merge(case: MergeCase) {
    with_case_environment(case, |expectation, env| match expectation {
        MergeExpectation::Pr {
            cli,
            expected_reference,
            expected_files,
            expected_show_outdated,
        } => {
            let merged = cli.load_and_merge_with_env(env).expect("merge pr args");
            assert_eq!(merged.reference.as_deref(), expected_reference);
            assert_eq!(merged.files, to_owned_vec(expected_files));
            assert_eq!(merged.show_outdated, expected_show_outdated);
        }
        MergeExpectation::Issue {
            cli,
            expected_reference,
        } => {
            let merged = cli.load_and_merge_with_env(env).expect("merge issue args");
            assert_eq!(merged.reference.as_deref(), expected_reference);
        }
        MergeExpectation::Resolve {
            cli,
            expected_reference,
            expected_message,
        } => {
            let merged = cli
                .load_and_merge_with_env(env)
                .expect("merge resolve args");
            assert_eq!(merged.reference, expected_reference);
            assert_eq!(merged.message.as_deref(), expected_message);
        }
    });
}

fn assert_cli_preserves(case: MergeCase) {
    with_case_environment(case, |expectation, env| match expectation {
        MergeExpectation::Pr {
            cli,
            expected_reference,
            expected_files,
            expected_show_outdated,
        } => {
            let snapshot = cli.clone();
            let merged = cli.load_and_merge_with_env(env).expect("merge pr args");
            assert_eq!(cli.reference, snapshot.reference);
            assert_eq!(cli.files, snapshot.files);
            assert_eq!(cli.show_outdated, snapshot.show_outdated);
            assert_eq!(merged.reference.as_deref(), expected_reference);
            assert_eq!(merged.files, to_owned_vec(expected_files));
            assert_eq!(merged.show_outdated, expected_show_outdated);
        }
        MergeExpectation::Issue {
            cli,
            expected_reference,
        } => {
            let snapshot = cli.clone();
            let merged = cli.load_and_merge_with_env(env).expect("merge issue args");
            assert_eq!(cli.reference, snapshot.reference);
            assert_eq!(merged.reference.as_deref(), expected_reference);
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
            assert_eq!(cli.reference, snapshot.reference);
            assert_eq!(cli.message, snapshot.message);
            assert_eq!(merged.reference, expected_reference);
            assert_eq!(merged.message.as_deref(), expected_message);
        }
    });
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
fn load_and_merge_merges_sources(#[case] case: MergeCase) {
    assert_cli_merge(case);
}

#[rstest]
#[case::pr(merge_case(MergeSubcommand::Pr, MergeScenario::CliOverEnv))]
#[case::issue(merge_case(MergeSubcommand::Issue, MergeScenario::CliOverEnv))]
#[case::resolve(merge_case(MergeSubcommand::Resolve, MergeScenario::CliOverEnv))]
fn load_and_merge_preserves_cli_instance(#[case] case: MergeCase) {
    assert_cli_preserves(case);
}

#[test]
fn pr_merge_without_env_or_file_settings_keeps_cli_values() {
    let env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_PR_ENV);
    let cli = PrArgs {
        reference: Some("cli_ref".to_owned()),
        files: vec!["cli.txt".to_owned()],
        show_outdated: true,
    };

    let merged = cli
        .load_and_merge_with_env(env.env())
        .expect("merge pr args without env or file settings");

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
fn pr_merge_without_env_or_file_settings_uses_cli_defaults() {
    let env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_PR_ENV);
    let cli = PrArgs::default();

    let merged = cli
        .load_and_merge_with_env(env.env())
        .expect("merge pr defaults without env or file settings");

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
fn issue_merge_without_env_or_file_settings_keeps_cli_reference() {
    let env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_ISSUE_ENV);
    let cli = IssueArgs {
        reference: Some("issue_ref".to_owned()),
    };

    let merged = cli
        .load_and_merge_with_env(env.env())
        .expect("merge issue args without env or file settings");

    assert_eq!(
        merged.reference.as_deref(),
        Some("issue_ref"),
        "the CLI reference must survive absent env and file settings",
    );
}

#[rstest]
#[case::keeps_cli_message(Some("cli message"), Some("cli message"))]
#[case::defaults_message_to_none(None, None)]
fn resolve_merge_without_env_or_file_settings_preserves_message(
    #[case] cli_message: Option<&str>,
    #[case] expected_message: Option<&str>,
) {
    let env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_RESOLVE_ENV);
    let cli = ResolveArgs {
        reference: "resolve_ref".to_owned(),
        message: cli_message.map(str::to_owned),
    };

    let merged = cli
        .load_and_merge_with_env(env.env())
        .expect("merge resolve args without env or file settings");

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
