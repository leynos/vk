//! Process-level regression for a failed diagnostic write on command exit.

#![cfg(unix)]

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
#[cfg(target_os = "linux")]
use vk::banners::START_BANNER;

#[cfg(target_os = "linux")]
#[path = "utils/sequential.rs"]
mod sequential;
#[cfg(target_os = "linux")]
mod utils;
#[cfg(target_os = "linux")]
use sequential::set_sequential_responder;
#[cfg(target_os = "linux")]
use utils::start_mitm;

/// Run a valid resolve command whose missing token is classified as exit 2.
fn missing_auth_command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vk"));
    command
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_CONFIG_DIRS", home)
        .current_dir(home)
        .args([
            "resolve",
            "https://github.com/acme/widgets/pull/42#discussion_r1",
        ]);
    command
}

#[test]
fn missing_auth_keeps_its_exit_code_when_stderr_write_fails() {
    let home = tempfile::tempdir().expect("create an isolated config home");
    let ordinary = missing_auth_command(home.path())
        .output()
        .expect("run the missing-auth precondition");
    let diagnostic = String::from_utf8(ordinary.stderr).expect("ordinary stderr is UTF-8");
    assert_eq!(
        ordinary.status.code(),
        Some(2),
        "missing auth must exit 2: {diagnostic}"
    );
    assert!(
        diagnostic.contains("GitHub token not set"),
        "the precondition must reach the classified stderr path: {diagnostic}"
    );

    let devices = Dir::open_ambient_dir("/dev", ambient_authority())
        .expect("open the local device directory");
    let mut options = OpenOptions::new();
    options.write(true);
    let mut full = match devices.open_with("full", &options) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => panic!("open failing stderr device: {error}"),
    };
    assert!(
        full.write_all(b"stderr precondition\n").is_err(),
        "the device must reject writes before testing the exit path"
    );
    let failed = missing_auth_command(home.path())
        .stderr(Stdio::from(full.into_std()))
        .output()
        .expect("run with failing stderr");
    assert_eq!(
        failed.status.code(),
        Some(2),
        "failed stderr must not replace the missing-auth exit code with a panic"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn pr_summary_write_failure_is_visible_with_default_log_filter() {
    // Linux prlimit sets an exact byte limit; ignoring SIGXFSZ lets the write
    // return EFBIG after the opening banner has consumed its allowance.
    let (address, handler, shutdown) = start_mitm().await.expect("start loopback server");
    set_sequential_responder(
        &handler,
        vec![
            include_str!("fixtures/review_threads_multiple_files.json").to_owned(),
            include_str!("fixtures/reviews_empty.json").to_owned(),
        ],
    );
    let output = tokio::task::spawn_blocking(move || {
        let home = tempfile::tempdir().expect("create isolated home");
        let output_file = tempfile::tempfile().expect("create bounded stdout file");
        let mut command = Command::new("sh");
        command
            .env_clear()
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path())
            .env("GITHUB_TOKEN", "dummy")
            .env("GITHUB_GRAPHQL_URL", format!("http://{address}/graphql"))
            .args([
                "-c",
                "trap '' XFSZ; exec prlimit --fsize=\"$1\" -- \"$2\" pr \"$3\"",
                "sh",
                &(START_BANNER.len() + 1).to_string(),
                env!("CARGO_BIN_EXE_vk"),
                "https://github.com/leynos/shared-actions/pull/42",
            ])
            .stdout(Stdio::from(output_file));
        command.output().expect("run vk pr with bounded stdout")
    })
    .await
    .expect("join command worker");
    shutdown.shutdown().await;
    let diagnostic = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(
        diagnostic.contains("ERROR"),
        "default stderr must retain error severity: {diagnostic}"
    );
    assert!(
        diagnostic.contains("Failed to write summary"),
        "summary failure must reach stderr: {diagnostic}"
    );
    assert!(
        diagnostic.contains("File too large"),
        "stderr must contain the write error: {diagnostic}"
    );
}
