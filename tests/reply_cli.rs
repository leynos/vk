//! Verify validation order, configuration isolation and framing at the executable boundary.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use rstest::rstest;
use serde_json::Value;

#[path = "reply_cli/pool.rs"]
mod pool;
#[path = "support/stub.rs"]
mod stub;

/// Build a child with no access to ambient GitHub settings or credentials.
fn reply() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vk"));
    command
        .env_clear()
        .args(["reply", "1#issuecomment-42", "--repo", "o/r", "--json"]);
    command
}

/// Read exactly one safe diagnostic. A second document fails deserialization.
fn diagnostic(output: &Output, exit: i32) -> Result<Value, Box<dyn std::error::Error>> {
    assert_eq!(output.status.code(), Some(exit), "wrong reply exit class");
    assert!(output.stdout.is_empty(), "diagnostics belong on stderr");
    assert!(
        output.stderr.ends_with(b"\n"),
        "machine framing requires a newline"
    );
    let error: Value = serde_json::from_slice(&output.stderr)?;
    assert_eq!(
        error.get("kind").ok_or("missing kind")?,
        "vk.reply.diagnostic",
        "expected reply framing"
    );
    assert_eq!(
        error.get("write_state").ok_or("missing write_state")?,
        "not_posted",
        "validation must precede all writes"
    );
    Ok(error)
}

#[test]
fn invalid_body_precedes_authentication() -> Result<(), Box<dyn std::error::Error>> {
    let output = reply().args(["--message", " "]).output()?;
    let error = diagnostic(&output, 2)?;
    assert_eq!(
        error.get("code").ok_or("missing code")?,
        "invalid_body",
        "body must precede credentials"
    );
    Ok(())
}

#[rstest]
#[case::no_source(&[], "invalid_arguments")]
#[case::conflict(&["-F","-", "-m", "private-content"], "invalid_arguments")]
#[case::bad_uuid(&["-m","private-content","--tracking-id","bad"], "invalid_tracking_id")]
#[case::bad_mention(&["-m","private-content","--mention"], "invalid_mention")]
#[case::deadline(&["-m","private-content","--timeout","601s"], "invalid_timeout")]
#[case::marker(&["-m","private-content\nTracking-ID: abc"], "invalid_body")]
#[case::missing_file(&["-F","private-content/missing"], "body_unreadable")]
fn rejects_invalid_inputs(
    #[case] args: &[&str],
    #[case] expected: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let output = reply().env("RUST_LOG", "trace").args(args).output()?;
    let error = diagnostic(&output, 2)?;
    assert_eq!(
        error.get("code").ok_or("missing code")?,
        expected,
        "unexpected rejection"
    );
    assert!(
        !error.to_string().contains("private-content"),
        "diagnostic exposed input"
    );
    Ok(())
}

#[rstest]
#[case("--github-token")]
#[case("--transcript")]
fn refuses_personal_options(#[case] flag: &str) -> Result<(), Box<dyn std::error::Error>> {
    let output = Command::new(env!("CARGO_BIN_EXE_vk"))
        .env_clear()
        .args([
            flag,
            "private-content",
            "reply",
            "#issuecomment-1",
            "--json",
            "-m",
            "hello",
        ])
        .output()?;
    let error = diagnostic(&output, 2)?;
    assert_eq!(
        error.get("code").ok_or("missing code")?,
        "incompatible_option",
        "personal settings rejected"
    );
    assert!(
        !error.to_string().contains("private-content"),
        "diagnostic exposed input"
    );
    Ok(())
}

#[rstest]
#[case::nul(vec![0])]
#[case::encoding(vec![255])]
#[case::oversize(vec![b'x';60_001])]
fn bounds_stdin(#[case] bytes: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
    let mut child = reply()
        .args(["-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("missing input pipe")?
        .write_all(&bytes)?;
    let error = diagnostic(&child.wait_with_output()?, 2)?;
    assert_eq!(
        error.get("code").ok_or("missing code")?,
        "invalid_body",
        "stdin must undergo validation"
    );
    Ok(())
}

#[cfg(unix)]
#[rstest]
#[case("vk/config.toml", 2, "config_too_permissive")]
#[case("credential", 3, "token_file_too_permissive")]
fn refuses_exposed_files(
    #[case] exposed: &str,
    #[case] exit: i32,
    #[case] code: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use cap_std::fs::{Dir, Permissions, PermissionsExt};
    let home = tempfile::tempdir()?;
    let dir = Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())?;
    dir.create_dir("vk")?;
    dir.write(
        "vk/config.toml",
        "[reply]\ngithub_token_file='~/credential'\nlifecycle_login='owner'\n",
    )?;
    dir.write("credential", "fake-secret")?;
    for path in ["vk/config.toml", "credential"] {
        let mode = if path == exposed { 0o640 } else { 0o600 };
        dir.set_permissions(path, Permissions::from_mode(mode))?;
    }
    let output = reply()
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .args(["-m", "hello"])
        .output()?;
    let error = diagnostic(&output, exit)?;
    assert_eq!(
        error.get("code").ok_or("missing code")?,
        code,
        "wrong permissions diagnostic"
    );
    assert!(
        error
            .get("message")
            .ok_or("missing message")?
            .as_str()
            .is_some_and(|text| text.contains("640") && text.contains("chmod 600")),
        "missing safe remedy"
    );
    Ok(())
}

#[tokio::test]
async fn waits_for_stdin_only_until_the_deadline() -> Result<(), Box<dyn std::error::Error>> {
    let mut child = tokio::process::Command::from(reply())
        .kill_on_drop(true)
        .args(["-F", "-", "--timeout", "100ms"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // wait_with_output closes the child's input unless this test owns it.
    let _open_pipe = child.stdin.take().ok_or("missing input pipe")?;
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait_with_output())
        .await??;
    let error = diagnostic(&output, 8)?;
    assert_eq!(
        error.get("class").and_then(Value::as_str),
        Some("timeout"),
        "a stalled input stream must not outlive the overall deadline"
    );
    Ok(())
}

#[test]
fn invalid_cli_timeout_precedes_selected_configuration() -> Result<(), Box<dyn std::error::Error>> {
    let home = tempfile::tempdir()?;
    let output = reply()
        .args(["-m", "hello", "--timeout", "0s", "--config-path"])
        .arg(home.path().join("absent.toml"))
        .output()?;
    let error = diagnostic(&output, 2)?;
    assert_eq!(
        error.get("code").and_then(Value::as_str),
        Some("invalid_timeout"),
        "the CLI deadline must be established before preference discovery"
    );
    Ok(())
}

#[test]
fn failed_checkout_lookup_does_not_become_absence() -> Result<(), Box<dyn std::error::Error>> {
    let empty = tempfile::tempdir()?;
    let output = Command::new(env!("CARGO_BIN_EXE_vk"))
        .env_clear()
        .env("PATH", empty.path())
        .env("HOME", empty.path())
        .current_dir(empty.path())
        .args(["reply", "#issuecomment-42", "--json", "-m", "Private body."])
        .output()?;
    let error = diagnostic(&output, 1)?;
    assert_eq!(
        error.get("code").ok_or("missing code")?,
        "repository_discovery_failed",
        "a missing Git process should be distinguishable from an unset origin"
    );
    Ok(())
}

#[test]
fn unknown_option_uses_reply_json() -> Result<(), Box<dyn std::error::Error>> {
    let output = Command::new(env!("CARGO_BIN_EXE_vk"))
        .env_clear()
        .args(["reply", "--no-such-option", "--json"])
        .output()?;
    let error = diagnostic(&output, 2)?;
    assert_eq!(
        error.get("code").ok_or("missing code")?,
        "invalid_arguments",
        "clap failures must use the reply grammar diagnostic"
    );
    Ok(())
}

#[test]
fn ignores_relative_xdg_credentials() -> Result<(), Box<dyn std::error::Error>> {
    let home = tempfile::tempdir()?;
    let dir = cap_std::fs::Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())?;
    dir.create_dir_all("decoy/vk")?;
    dir.create_dir_all(".config/vk")?;
    dir.write("decoy/vk/config.toml", "invalid TOML")?;
    dir.write(
        ".config/vk/config.toml",
        "[reply]\ngithub_token_file='~/credential'\nlifecycle_login='owner'\n",
    )?;
    dir.write("credential", "")?;
    #[cfg(unix)]
    {
        use cap_std::fs::{Permissions, PermissionsExt};
        dir.set_permissions(".config/vk/config.toml", Permissions::from_mode(0o600))?;
        dir.set_permissions("credential", Permissions::from_mode(0o600))?;
    }
    let output = reply()
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", "decoy")
        .args(["-m", "hello"])
        .output()?;
    let error = diagnostic(&output, 3)?;
    assert_eq!(
        error.get("code").ok_or("missing code")?,
        "token_file_empty",
        "the absolute HOME configuration must be used"
    );
    Ok(())
}
