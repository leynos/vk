//! Process-level regression for a failed diagnostic write on command exit.

#![cfg(unix)]

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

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
