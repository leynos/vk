//! Windows-only selector anchoring tests.

use super::{TestFile, load_pr, sandbox_env, selected_config_path_with_env, write_file};
use std::path::Path;
use std::sync::Arc;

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

/// A drive-relative selector is rejected rather than escaping the directory.
#[cfg(windows)]
#[test]
fn drive_relative_selectors_are_rejected() {
    let env = sandbox_env(std::path::Path::new(r"C:\workspace"))
        .with_var("VK_CONFIG_PATH", r"C:selected.toml");

    let environment_error = selected_config_path_with_env(None, &env)
        .expect_err("a drive-relative environment selector must fail");
    let cli_error = selected_config_path_with_env(Some(Path::new(r"C:selected.toml")), &env)
        .expect_err("a drive-relative CLI selector must fail");

    for error in [&environment_error, &cli_error] {
        assert!(
            matches!(
                error.as_ref(),
                ortho_config::OrthoError::File { path, source }
                    if path == Path::new(r"C:selected.toml")
                        && source.downcast_ref::<std::io::Error>().map(std::io::Error::kind)
                            == Some(std::io::ErrorKind::InvalidInput)
            ),
            "drive-relative refusal must retain the selected path and typed cause: {error:?}",
        );
    }
    for rendered in [format!("{environment_error}"), format!("{cli_error}")] {
        assert!(
            rendered.contains("drive-relative"),
            "the diagnostic must explain the drive-relative refusal: {rendered}",
        );
    }
}

/// A drive-less injected directory cannot anchor a rooted selector.
#[cfg(windows)]
#[test]
fn a_drive_less_injected_directory_rejects_a_rooted_selector() {
    let env = sandbox_env(Path::new(r"\workspace")).with_var("VK_CONFIG_PATH", r"\selected.toml");

    let error = selected_config_path_with_env(None, &env)
        .expect_err("a drive-less root cannot be anchored");

    assert!(
        matches!(
            error.as_ref(),
            ortho_config::OrthoError::File { path, source }
                if path == Path::new(r"\selected.toml")
                    && source.downcast_ref::<std::io::Error>().map(std::io::Error::kind)
                        == Some(std::io::ErrorKind::InvalidInput)
        ),
        "the rooted selector must retain its path and typed input failure: {error:?}",
    );
    assert!(
        format!("{error}").contains("absolute"),
        "the diagnostic must explain the incomplete anchor: {error}",
    );
}
