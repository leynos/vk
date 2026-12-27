//! Executable diagnostics for pool validation, selection and hostile preferences.

use std::io;
use std::path::Path;
use std::process::Command;

use cap_std::fs::Dir;
use rstest::rstest;
use serde_json::Value;
use tempfile::TempDir;

use super::{diagnostic, reply, stub::StubServer};

/// Write one private host file inside a temporary home.
fn write_file(dir: &Dir, name: &Path, contents: &[u8], mode: u32) -> io::Result<()> {
    dir.write(name, contents)?;
    #[cfg(unix)]
    {
        use cap_std::fs::{Permissions, PermissionsExt};
        dir.set_permissions(name, Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

/// Create a private home with a vk config and optional credential files.
///
/// The config's placeholder API origin is replaced with a recording loopback
/// server so each test can prove that invalid input sends no HTTP request.
fn home(
    config: &str,
    files: &[(&str, &str)],
) -> Result<(TempDir, StubServer), Box<dyn std::error::Error>> {
    let stub = StubServer::start();
    let rewritten_config = config.replace("http://127.0.0.1:9", stub.url());
    let home = tempfile::tempdir()?;
    let dir = Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())?;
    dir.create_dir("vk")?;
    write_file(
        &dir,
        Path::new("vk/config.toml"),
        rewritten_config.as_bytes(),
        0o600,
    )?;
    for (name, contents) in files {
        write_file(&dir, Path::new(name), contents.as_bytes(), 0o600)?;
    }
    Ok((home, stub))
}

/// Build a reply invocation whose host home is the supplied temporary directory.
fn command(home: &TempDir) -> Command {
    let mut command = reply();
    command
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path());
    command
}

/// Assert that an invalid host configuration never reached the origin.
fn assert_no_requests(stub: &StubServer) {
    let requests = stub.requests();
    assert!(
        requests.is_empty(),
        "invalid input must not send HTTP requests: {requests:?}"
    );
}

/// Two valid synthetic credentials in a loopback pool.
const POOL: &str = concat!(
    "[reply]\n",
    "github_token_files = ['~/reply-a', '~/reply-b']\n",
    "lifecycle_login = 'owner'\n",
    "api_origin = 'http://127.0.0.1:9'\n"
);
/// Synthetic secrets used only by these tests.
const SECRETS: [(&str, &str); 2] = [
    ("reply-a", "synthetic-secret-a"),
    ("reply-b", "synthetic-secret-b"),
];

/// Assert that a diagnostic is safe and carries the expected machine code.
fn assert_safe_diagnostic(error: &Value, code: &str, secrets: &[&str]) {
    assert_eq!(
        error.get("code").and_then(Value::as_str),
        Some(code),
        "unexpected diagnostic: {error}"
    );
    let rendered = error.to_string();
    for secret in secrets {
        assert!(
            !rendered.contains(secret),
            "diagnostic exposed {secret}: {rendered}"
        );
    }
}

#[rstest]
#[case::conflict(
    concat!(
        "[reply]\ngithub_token_file = '~/reply-a'\n",
        "github_token_files = ['~/reply-a']\nlifecycle_login = 'owner'\n",
        "api_origin = 'http://127.0.0.1:9'\n"
    ),
    None,
    2,
    "conflicting_token_sources"
)]
#[case::conflict_empty(
    concat!(
        "[reply]\ngithub_token_file = '~/reply-a'\n",
        "github_token_files = []\nlifecycle_login = 'owner'\n",
        "api_origin = 'http://127.0.0.1:9'\n"
    ),
    None,
    2,
    "conflicting_token_sources"
)]
#[case::empty_pool(
    "[reply]\ngithub_token_files = []\nlifecycle_login = 'owner'\napi_origin = 'http://127.0.0.1:9'\n",
    None,
    2,
    "empty_token_pool"
)]
#[case::absent(
    "[reply]\nlifecycle_login = 'owner'\napi_origin = 'http://127.0.0.1:9'\n",
    None,
    2,
    "invalid_configuration"
)]
#[case::bad_list_type(
    "[reply]\ngithub_token_files = '~/reply-a'\nlifecycle_login = 'owner'\napi_origin = 'http://127.0.0.1:9'\n",
    None,
    2,
    "invalid_configuration"
)]
#[case::relative_path(
    "[reply]\ngithub_token_files = ['reply-a']\nlifecycle_login = 'owner'\napi_origin = 'http://127.0.0.1:9'\n",
    None,
    2,
    "invalid_configuration"
)]
#[case::unsupported_placeholder(
    "[reply]\ngithub_token_files = ['${OTHER}/reply-a']\nlifecycle_login = 'owner'\napi_origin = 'http://127.0.0.1:9'\n",
    None,
    2,
    "invalid_configuration"
)]
#[case::unset_placeholder(
    "[reply]\ngithub_token_files = ['${CREDENTIALS_DIRECTORY}/reply-a']\nlifecycle_login = 'owner'\napi_origin = 'http://127.0.0.1:9'\n",
    None,
    2,
    "invalid_configuration"
)]
#[case::duplicate_name(
    "[reply]\ngithub_token_files = ['~/a/key', '~/b/key']\nlifecycle_login = 'owner'\napi_origin = 'http://127.0.0.1:9'\n",
    None,
    2,
    "duplicate_token_name"
)]
#[case::selection_required(POOL, None, 2, "credential_selection_required")]
#[case::unknown_selector(POOL, Some("private-selector"), 2, "unknown_reply_credential")]
#[case::singular_selector(
    "[reply]\ngithub_token_file = '~/reply-a'\nlifecycle_login = 'owner'\napi_origin = 'http://127.0.0.1:9'\n",
    Some("private-selector"),
    2,
    "unknown_reply_credential"
)]
fn rejects_invalid_host_pool_configuration(
    #[case] config: &str,
    #[case] selector: Option<&str>,
    #[case] exit: i32,
    #[case] code: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let (home, stub) = home(config, &SECRETS)?;
    let mut command = command(&home);
    if let Some(selected_path) = selector {
        command.args(["--posting-credential", selected_path]);
    }
    let output = command.args(["-m", "hello"]).output()?;
    let error = diagnostic(&output, exit)?;
    assert_safe_diagnostic(
        &error,
        code,
        &[
            "synthetic-secret-a",
            "synthetic-secret-b",
            "reply-a",
            "reply-b",
            "private-selector",
        ],
    );
    assert_no_requests(&stub);
    Ok(())
}

#[test]
fn rejects_duplicate_token_values_without_exposing_them() -> Result<(), Box<dyn std::error::Error>>
{
    let (home, stub) = home(
        POOL,
        &[
            ("reply-a", " synthetic-secret-a \n"),
            ("reply-b", "synthetic-secret-a\r\n"),
        ],
    )?;
    let output = command(&home)
        .args(["--posting-credential", "reply-a", "-m", "hello"])
        .output()?;
    let error = diagnostic(&output, 3)?;
    assert_safe_diagnostic(&error, "duplicate_token_value", &["synthetic-secret-a"]);
    assert_no_requests(&stub);
    Ok(())
}

#[rstest]
#[case::missing(None, "token_file_unreadable")]
#[case::empty(Some(" \n"), "token_file_empty")]
#[case::malformed(Some("two words"), "token_file_invalid")]
fn rejects_invalid_unselected_pool_members(
    #[case] second: Option<&str>,
    #[case] code: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut files = vec![("reply-a", "synthetic-secret-a")];
    if let Some(contents) = second {
        files.push(("reply-b", contents));
    }
    let (home, stub) = home(POOL, &files)?;
    let output = command(&home)
        .args(["--posting-credential", "reply-a", "-m", "hello"])
        .output()?;
    let error = diagnostic(&output, 3)?;
    assert_safe_diagnostic(&error, code, &["synthetic-secret-a", "reply-b"]);
    assert_no_requests(&stub);
    Ok(())
}

#[cfg(unix)]
#[test]
fn rejects_permissive_unselected_pool_member() {
    use cap_std::fs::{Permissions, PermissionsExt};

    let (home, stub) = home(POOL, &SECRETS).expect("prepare the test fixture");
    let dir = Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())
        .expect("prepare the test fixture");
    dir.set_permissions("reply-b", Permissions::from_mode(0o640))
        .expect("prepare the test fixture");
    let output = command(&home)
        .args(["--posting-credential", "reply-a", "-m", "hello"])
        .output()
        .expect("capture command output");
    let error = diagnostic(&output, 3).expect("prepare the test fixture");
    assert_safe_diagnostic(&error, "token_file_too_permissive", &["synthetic-secret-a"]);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .expect("missing message");
    assert!(
        message.contains("640") && message.contains("chmod 600"),
        "missing safe permissions remedy: {message}"
    );
    assert_no_requests(&stub);
}

#[test]
fn project_preferences_cannot_select_a_pool_credential() -> Result<(), Box<dyn std::error::Error>> {
    let (home, stub) = home(POOL, &SECRETS)?;
    let dir = Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())?;
    write_file(
        &dir,
        Path::new("selected.toml"),
        "[cmds.reply]\njson = true\nposting_credential = 'reply-b'\n".as_bytes(),
        0o600,
    )?;
    let output = command(&home)
        .env("VK_CMDS_REPLY_POSTING_CREDENTIAL", "reply-b")
        .arg("--config-path")
        .arg(home.path().join("selected.toml"))
        .args(["-m", "hello"])
        .output()?;
    let error = diagnostic(&output, 2)?;
    assert_safe_diagnostic(&error, "credential_selection_required", &["reply-b"]);
    assert_no_requests(&stub);
    Ok(())
}

#[test]
fn rejects_relative_credentials_directory() -> Result<(), Box<dyn std::error::Error>> {
    let config = concat!(
        "[reply]\n",
        "github_token_files = ['${CREDENTIALS_DIRECTORY}/reply-a']\n",
        "lifecycle_login = 'owner'\n",
        "api_origin = 'http://127.0.0.1:9'\n"
    );
    let (home, stub) = home(config, &[("reply-a", "synthetic-secret-a")])?;
    let output = command(&home)
        .env("CREDENTIALS_DIRECTORY", "relative")
        .args(["-m", "hello"])
        .output()?;
    let error = diagnostic(&output, 2)?;
    assert_safe_diagnostic(&error, "invalid_configuration", &["synthetic-secret-a"]);
    assert_no_requests(&stub);
    Ok(())
}
