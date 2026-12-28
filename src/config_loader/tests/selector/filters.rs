//! File-filter precedence tests for the selector-aware subcommand loader.

use super::{TestFile, load_subcommand_args_with_env, sandbox_with};
use crate::cli_args::PrArgs;
use rstest::rstest;
use std::sync::Arc;

const ARRAY_FILES: &str = "[cmds.pr]\nfiles = [\"configured.txt\"]\n";
const SCALAR_FILES: &str = "[cmds.pr]\nfiles = \"configured.txt\"\n";

/// One file-filter precedence case.
struct FilterCase {
    /// Selected-file contents.
    content: &'static str,
    /// Optional environment key and value.
    env: Option<(&'static str, &'static str)>,
    /// CLI file filters.
    cli_files: &'static [&'static str],
    /// Expected effective file filters.
    expected: &'static [&'static str],
}

#[rstest]
#[case::configured_only(FilterCase {
    content: ARRAY_FILES,
    env: None,
    cli_files: &[],
    expected: &["configured.txt"],
})]
#[case::cli_over_file(FilterCase {
    content: ARRAY_FILES,
    env: None,
    cli_files: &["from-cli.txt"],
    expected: &["from-cli.txt"],
})]
#[case::environment_array_over_file(FilterCase {
    content: ARRAY_FILES,
    env: Some(("VK_CMDS_PR_FILES", "[\"from-env.txt\"]")),
    cli_files: &[],
    expected: &["from-env.txt"],
})]
#[case::environment_singleton_over_array(FilterCase {
    content: ARRAY_FILES,
    env: Some(("VK_CMDS_PR_FILES", "from-env.txt")),
    cli_files: &[],
    expected: &["from-env.txt"],
})]
#[case::environment_singleton_over_scalar(FilterCase {
    content: SCALAR_FILES,
    env: Some(("VK_CMDS_PR_FILES", "from-env.txt")),
    cli_files: &[],
    expected: &["from-env.txt"],
})]
#[case::cli_over_environment_singleton(FilterCase {
    content: SCALAR_FILES,
    env: Some(("VK_CMDS_PR_FILES", "from-env.txt")),
    cli_files: &["from-cli.txt"],
    expected: &["from-cli.txt"],
})]
fn file_filter_precedence(#[case] case: FilterCase) -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, env, path) = sandbox_with(&TestFile::new("selected.toml", case.content))?;
    let case_env = match case.env {
        Some((key, value)) => Arc::new((*env).clone().with_var(key, value)),
        None => env,
    };
    let cli = PrArgs {
        files: case
            .cli_files
            .iter()
            .map(|file| (*file).to_owned())
            .collect(),
        ..PrArgs::default()
    };

    let merged = load_subcommand_args_with_env(&cli, Some(&path), case_env)
        .expect("load the file-filter case");
    let expected: Vec<String> = case
        .expected
        .iter()
        .map(|file| (*file).to_owned())
        .collect();

    assert_filters(&merged.files, &expected);
    Ok(())
}

/// Check the decoded values independently of fixture setup.
fn assert_filters(actual: &[String], expected: &[String]) {
    assert_eq!(
        actual, expected,
        "the effective filters must match the highest layer",
    );
}
