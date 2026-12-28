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
#[expect(
    clippy::panic_in_result_fn,
    reason = "Result propagates fixture errors while assertions identify contract failures"
)]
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
fn invalid_body_precedes_authentication() {
    let output = reply()
        .args(["--message", " "])
        .output()
        .expect("capture command output");
    let error = diagnostic(&output, 2).expect("read usage diagnostic");
    assert_eq!(
        error.get("code").expect("missing code"),
        "invalid_body",
        "body must precede credentials"
    );
}

#[rstest]
#[case::no_source(&[], "invalid_arguments")]
#[case::conflict(&["-F","-", "-m", "private-content"], "invalid_arguments")]
#[case::bad_uuid(&["-m","private-content","--tracking-id","bad"], "invalid_tracking_id")]
#[case::bad_mention(&["-m","private-content","--mention"], "invalid_mention")]
#[case::deadline(&["-m","private-content","--timeout","601s"], "invalid_timeout")]
#[case::marker(&["-m","private-content\nTracking-ID: abc"], "invalid_body")]
#[case::missing_file(&["-F","private-content/missing"], "body_unreadable")]
fn rejects_invalid_inputs(#[case] args: &[&str], #[case] expected: &str) {
    let output = reply()
        .env("RUST_LOG", "trace")
        .args(args)
        .output()
        .expect("capture command output");
    let error = diagnostic(&output, 2).expect("read usage diagnostic");
    assert_eq!(
        error.get("code").expect("missing code"),
        expected,
        "unexpected rejection"
    );
    assert!(
        !error.to_string().contains("private-content"),
        "diagnostic exposed input"
    );
}

#[rstest]
#[case("--github-token")]
#[case("--transcript")]
fn refuses_personal_options(#[case] flag: &str) {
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
        .output()
        .expect("capture command output");
    let error = diagnostic(&output, 2).expect("read usage diagnostic");
    assert_eq!(
        error.get("code").expect("missing code"),
        "incompatible_option",
        "personal settings rejected"
    );
    assert!(
        !error.to_string().contains("private-content"),
        "diagnostic exposed input"
    );
}

#[rstest]
#[case::nul(vec![0])]
#[case::encoding(vec![255])]
#[case::oversize(vec![b'x';60_001])]
fn bounds_stdin(#[case] bytes: Vec<u8>) {
    let mut child = reply()
        .args(["-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("prepare the test fixture");
    child
        .stdin
        .take()
        .expect("missing input pipe")
        .write_all(&bytes)
        .expect("prepare the test fixture");
    let error = diagnostic(
        &child.wait_with_output().expect("capture command output"),
        2,
    )
    .expect("read usage diagnostic");
    assert_eq!(
        error.get("code").expect("missing code"),
        "invalid_body",
        "stdin must undergo validation"
    );
}

#[cfg(unix)]
#[rstest]
#[case("vk/config.toml", 2, "config_too_permissive")]
#[case("credential", 3, "token_file_too_permissive")]
fn refuses_exposed_files(#[case] exposed: &str, #[case] exit: i32, #[case] code: &str) {
    use cap_std::fs::{Dir, Permissions, PermissionsExt};
    let home = tempfile::tempdir().expect("prepare the test fixture");
    let dir = Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())
        .expect("prepare the test fixture");
    dir.create_dir("vk").expect("prepare the test fixture");
    dir.write(
        "vk/config.toml",
        "[reply]\ngithub_token_file='~/credential'\nlifecycle_login='owner'\n",
    )
    .expect("prepare the test fixture");
    dir.write("credential", "fake-secret")
        .expect("prepare the test fixture");
    for path in ["vk/config.toml", "credential"] {
        let mode = if path == exposed { 0o640 } else { 0o600 };
        dir.set_permissions(path, Permissions::from_mode(mode))
            .expect("prepare the test fixture");
    }
    let output = reply()
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .args(["-m", "hello"])
        .output()
        .expect("capture command output");
    let error = diagnostic(&output, exit).expect("prepare the test fixture");
    assert_eq!(
        error.get("code").expect("missing code"),
        code,
        "wrong permissions diagnostic"
    );
    assert!(
        error
            .get("message")
            .expect("missing message")
            .as_str()
            .is_some_and(|text| text.contains("640") && text.contains("chmod 600")),
        "missing safe remedy"
    );
}

#[tokio::test]
async fn waits_for_stdin_only_until_the_deadline() {
    let mut child = tokio::process::Command::from(reply())
        .kill_on_drop(true)
        .args(["-F", "-", "--timeout", "100ms"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("prepare the test fixture");
    // wait_with_output closes the child's input unless this test owns it.
    let _open_pipe = child.stdin.take().expect("missing input pipe");
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait_with_output())
        .await
        .expect("prepare the test fixture")
        .expect("prepare the test fixture");
    let error = diagnostic(&output, 8).expect("prepare the test fixture");
    assert_eq!(
        error.get("class").and_then(Value::as_str),
        Some("timeout"),
        "a stalled input stream must not outlive the overall deadline"
    );
}

#[test]
fn invalid_cli_timeout_precedes_selected_configuration() {
    let home = tempfile::tempdir().expect("prepare the test fixture");
    let output = reply()
        .args(["-m", "hello", "--timeout", "0s", "--config-path"])
        .arg(home.path().join("absent.toml"))
        .output()
        .expect("capture command output");
    let error = diagnostic(&output, 2).expect("read usage diagnostic");
    assert_eq!(
        error.get("code").and_then(Value::as_str),
        Some("invalid_timeout"),
        "the CLI deadline must be established before preference discovery"
    );
}

#[test]
fn failed_checkout_lookup_does_not_become_absence() {
    let empty = tempfile::tempdir().expect("prepare the test fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_vk"))
        .env_clear()
        .env("PATH", empty.path())
        .env("HOME", empty.path())
        .current_dir(empty.path())
        .args(["reply", "#issuecomment-42", "--json", "-m", "Private body."])
        .output()
        .expect("capture command output");
    let error = diagnostic(&output, 1).expect("prepare the test fixture");
    assert_eq!(
        error.get("code").expect("missing code"),
        "repository_discovery_failed",
        "a missing Git process should be distinguishable from an unset origin"
    );
}

#[test]
fn unknown_option_uses_reply_json() {
    let output = Command::new(env!("CARGO_BIN_EXE_vk"))
        .env_clear()
        .args(["reply", "--no-such-option", "--json"])
        .output()
        .expect("capture command output");
    let error = diagnostic(&output, 2).expect("read usage diagnostic");
    assert_eq!(
        error.get("code").expect("missing code"),
        "invalid_arguments",
        "clap failures must use the reply grammar diagnostic"
    );
}
