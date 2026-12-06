//! Format-specific configuration loading tests.
//!
//! Each enabled provider is exercised through the application loader, and the
//! YAML cases pin the YAML 1.2 scalar and duplicate-key contracts.

use super::{EXPLICIT_CONFIG_PATH_ENV, TestFile, load_bare_vk, sandbox_env, write_file};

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
