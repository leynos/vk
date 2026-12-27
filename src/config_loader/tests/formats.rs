//! Format-specific configuration loading tests.
//!
//! Each enabled provider is exercised through the application loader, and the
//! YAML cases pin the YAML 1.2 scalar and duplicate-key contracts.

use super::{EXPLICIT_CONFIG_PATH_ENV, TestFile, load_bare_vk, sandbox_env, write_file};
use crate::cli_args::PrArgs;
use crate::config_loader::subcommand::load_subcommand_args_with_env;
use std::sync::Arc;

/// Write `content` to `name` in a fresh YAML sandbox.
#[cfg(feature = "yaml")]
fn yaml_sandbox(
    name: &str,
    content: &str,
) -> Result<(tempfile::TempDir, std::path::PathBuf), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join(name);
    crate::fs_access::write_string(&path, content)?;
    Ok((dir, path))
}

/// Load the repository value from selected YAML content.
#[cfg(feature = "yaml")]
fn load_repository_from_yaml(content: &str) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let (dir, path) = yaml_sandbox("config.yaml", content)?;
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);
    Ok(load_bare_vk(env)?.repo)
}

/// Load the repository value from a selected file.
fn load_repository_from_file(
    file: &TestFile,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = write_file(dir.path(), file)?;
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);
    Ok(load_bare_vk(env)?.repo)
}

/// Load subcommand values from selected YAML content.
#[cfg(feature = "yaml")]
fn load_subcommand_from_yaml(content: &str) -> Result<PrArgs, Box<dyn std::error::Error>> {
    let (dir, path) = yaml_sandbox("subcommand.yaml", content)?;
    Ok(load_subcommand_args_with_env(
        &PrArgs::default(),
        Some(&path),
        Arc::new(sandbox_env(dir.path())),
    )?)
}

/// Load subcommand values from a selected file.
fn load_subcommand_from_file(file: &TestFile) -> Result<PrArgs, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = write_file(dir.path(), file)?;
    Ok(load_subcommand_args_with_env(
        &PrArgs::default(),
        Some(&path),
        Arc::new(sandbox_env(dir.path())),
    )?)
}

/// Load a selected file and render the resulting configuration error.
#[cfg(feature = "yaml")]
fn load_error_from_file(file: &TestFile) -> Result<String, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = write_file(dir.path(), file)?;
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &path);
    let err = load_bare_vk(env).expect_err("the selected file must fail the load");
    Ok(format!("{err}"))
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

/// Subcommand format cases enabled by the active feature set.
fn subcommand_format_cases() -> Vec<TestFile> {
    #[cfg_attr(
        not(any(feature = "json5", feature = "yaml")),
        expect(unused_mut, reason = "no optional format case extends the base list")
    )]
    let mut cases = vec![TestFile::new(
        "subcommand.toml",
        "[cmds.pr]\nshow_outdated = true\n",
    )];
    #[cfg(feature = "json5")]
    cases.push(TestFile::new(
        "subcommand.json5",
        "{\n  // JSON5 permits comments and unquoted keys.\n  cmds: { pr: { show_outdated: true } },\n}\n",
    ));
    #[cfg(feature = "yaml")]
    cases.push(TestFile::new(
        "subcommand.yaml",
        "cmds:\n  pr:\n    show_outdated: true\n",
    ));
    cases
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn enabled_formats_load_the_selected_subcommand() -> Result<(), Box<dyn std::error::Error>> {
    for file in subcommand_format_cases() {
        let merged = load_subcommand_from_file(&file)?;

        assert!(
            merged.show_outdated,
            "{} must supply the selected subcommand value",
            file.name,
        );
    }

    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn enabled_formats_load_the_repository() -> Result<(), Box<dyn std::error::Error>> {
    for (file, expected) in format_cases() {
        assert_eq!(
            load_repository_from_file(&file)?.as_deref(),
            Some(expected),
            "{} must load through the application loader",
            file.name,
        );
    }

    Ok(())
}

#[cfg(feature = "yaml")]
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn yaml_1_2_keeps_yes_no_on_and_off_as_strings() -> Result<(), Box<dyn std::error::Error>> {
    for scalar in ["yes", "no", "on", "off"] {
        let content = format!("repo: {scalar}\n");

        assert_eq!(
            load_repository_from_yaml(&content)?.as_deref(),
            Some(scalar),
            "YAML 1.2 must read `{scalar}` as a string, not a boolean",
        );
    }

    Ok(())
}

#[cfg(feature = "yaml")]
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn yaml_1_2_loads_true_and_false_as_booleans() -> Result<(), Box<dyn std::error::Error>> {
    for (scalar, expected) in [("true", true), ("false", false)] {
        let content = format!("cmds:\n  pr:\n    show_outdated: {scalar}\n");

        assert_eq!(
            load_subcommand_from_yaml(&content)?.show_outdated,
            expected,
            "YAML 1.2 must read `{scalar}` as a boolean",
        );
    }

    Ok(())
}

/// Assert that a selector naming a disabled format fails rather than falling
/// back to a valid automatic candidate.
#[cfg(any(not(feature = "json5"), not(feature = "yaml")))]
fn assert_disabled_format_fails(
    name: &'static str,
    content: &'static str,
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    write_file(
        dir.path(),
        &TestFile::new(".vk.toml", "repo = \"automatic\"\n"),
    )?;
    let selected = write_file(dir.path(), &TestFile::new(name, content))?;
    let env = sandbox_env(dir.path()).with_var(EXPLICIT_CONFIG_PATH_ENV, &selected);

    let global_error = load_bare_vk(env.clone()).expect_err("the disabled format must fail");
    let subcommand_error =
        load_subcommand_args_with_env(&PrArgs::default(), Some(&selected), Arc::new(env))
            .expect_err("the disabled subcommand format must fail");

    for rendered in [format!("{global_error}"), format!("{subcommand_error}")] {
        assert!(
            rendered.contains(name),
            "the diagnostic must name the selected file: {rendered}",
        );
    }

    Ok(())
}

#[cfg(not(feature = "json5"))]
#[test]
fn a_disabled_json5_selector_fails_instead_of_falling_back()
-> Result<(), Box<dyn std::error::Error>> {
    assert_disabled_format_fails(
        "selected.json5",
        "{ repo: \"selected\", cmds: { pr: { show_outdated: true } } }\n",
    )?;

    Ok(())
}

#[cfg(not(feature = "yaml"))]
#[test]
fn a_disabled_yaml_selector_fails_instead_of_falling_back() -> Result<(), Box<dyn std::error::Error>>
{
    assert_disabled_format_fails(
        "selected.yaml",
        "repo: \"selected\"\ncmds:\n  pr:\n    show_outdated: true\n",
    )?;

    Ok(())
}

#[cfg(feature = "yaml")]
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn yaml_duplicate_keys_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
    let rendered =
        load_error_from_file(&TestFile::new("duplicate.yaml", "repo: one\nrepo: two\n"))?;
    assert!(
        rendered.contains("duplicate.yaml"),
        "the diagnostic must name the selected file: {rendered}",
    );

    Ok(())
}
