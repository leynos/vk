//! Global configuration defaults and explicit path overrides.

use super::{
    Arc, GlobalArgs, OsString, Path, TestFile,
    load_global_args_without_cli_overrides_from_process_args, sandbox_env, write_file,
};

/// Load the injected invocation while keeping its sandbox alive.
fn setup_global_args_without_cli_overrides<I, F>(
    configure: F,
) -> Result<(tempfile::TempDir, GlobalArgs), Box<dyn std::error::Error>>
where
    I: IntoIterator<Item = OsString>,
    F: FnOnce(&Path) -> Result<I, Box<dyn std::error::Error>>,
{
    let dir = tempfile::tempdir()?;
    let env = Arc::new(sandbox_env(dir.path()));
    let global =
        load_global_args_without_cli_overrides_from_process_args(configure(dir.path())?, &env)?;
    Ok((dir, global))
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn load_global_args_without_cli_overrides_defaults_cleanly()
-> Result<(), Box<dyn std::error::Error>> {
    let (_sandbox, global) =
        setup_global_args_without_cli_overrides(|_| Ok([OsString::from("vk")]))?;
    assert!(global.repo.is_none());
    assert!(global.github_token.is_none());
    assert!(global.transcript.is_none());
    assert!(global.http_timeout.is_none());
    assert!(global.connect_timeout.is_none());

    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
fn load_global_args_without_cli_overrides_honours_config_path_override()
-> Result<(), Box<dyn std::error::Error>> {
    let (_sandbox, global) = setup_global_args_without_cli_overrides(|sandbox| {
        let config_path = write_file(
            sandbox,
            &TestFile::new("override.toml", "repo = \"from-config-path\"\n"),
        )?;

        Ok([
            OsString::from("vk"),
            OsString::from("--config-path"),
            config_path.into_os_string(),
            OsString::from("pr"),
            OsString::from("1"),
        ])
    })?;

    assert_eq!(global.repo.as_deref(), Some("from-config-path"));

    Ok(())
}
