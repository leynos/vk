//! Process layout and spawn helpers for reply behavioural tests.

use std::io;
use std::path::Path;
use std::process::Stdio;

use cap_std::fs::Dir;
use tokio::process::{Child, Command};

use super::super::github;
use super::super::sandbox::write;

/// Child standard streams for a spawned reply process.
pub(super) struct Streams {
    /// Standard output destination.
    pub(super) stdout: Stdio,
    /// Standard error destination.
    pub(super) stderr: Stdio,
}

impl Streams {
    /// Pair a chosen stdout with a piped stderr.
    pub(super) fn piped(stdout: Stdio) -> Self {
        Self {
            stdout,
            stderr: Stdio::piped(),
        }
    }
}

/// Arguments and environment for spawning one reply process.
pub(super) struct ReplyProcess<'a> {
    /// Scenario precondition understood by the loopback server.
    pub(super) case: &'a str,
    /// Additional command-line arguments.
    pub(super) args: &'a [&'a str],
    /// Message body supplied to the command.
    pub(super) body: &'a str,
    /// Private home directory path.
    pub(super) home: &'a Path,
    /// Whether to provision the two-entry pool layout.
    pub(super) pool: bool,
    /// Child standard streams.
    pub(super) streams: Streams,
}

/// Write token files for the chosen layout and return its configuration text.
pub(super) fn layout_config(dir: &Dir, origin: &str, pool: bool) -> io::Result<String> {
    if pool {
        write(dir, github::NAME_A, github::CREDENTIAL_A, 0o600)?;
        write(dir, github::NAME_B, github::CREDENTIAL_B, 0o600)?;
        return Ok(format!(
            "[reply]\ngithub_token_files=['${{CREDENTIALS_DIRECTORY}}/{}', \
             '${{CREDENTIALS_DIRECTORY}}/{}']\nlifecycle_login='octocat'\n\
             api_origin='{origin}'\n",
            github::NAME_A,
            github::NAME_B
        ));
    }
    write(dir, "token", github::CREDENTIAL, 0o600)?;
    Ok(format!(
        "[reply]\ngithub_token_file='~/token'\nlifecycle_login='octocat'\napi_origin='{origin}'\n"
    ))
}

/// Produce a synthetic message body for one process scenario.
pub(super) fn reply_body(case: &str) -> String {
    if case == "large preview" {
        // Each of these characters expands to six bytes on the JSON wire.
        "\u{1}".repeat(60_000)
    } else {
        "Private body.".to_owned()
    }
}

/// Spawn the reply executable with isolated home and loopback origin.
pub(super) fn spawn_reply(process: ReplyProcess<'_>) -> io::Result<Child> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vk"));
    command
        .env_clear()
        // Each behavioural case owns a child. Bound its async pool so parallel
        // cases do not multiply the host CPU count inside short deadlines.
        .env("TOKIO_WORKER_THREADS", "1")
        .env("HOME", process.home)
        .env("XDG_CONFIG_HOME", process.home);
    if process.pool {
        command.env("CREDENTIALS_DIRECTORY", process.home);
    }
    command
        .env(
            "VK_REPLY_TRACE",
            if process.case == "same author" {
                "0"
            } else {
                "1"
            },
        )
        .env("RUST_LOG", "trace")
        .args([
            "reply",
            "123#issuecomment-4002",
            "--repo",
            "acme/widgets",
            "-m",
            process.body,
            "--tracking-id",
            github::PREVIOUS,
        ])
        .args(process.args)
        .kill_on_drop(true)
        .stdout(process.streams.stdout)
        .stderr(process.streams.stderr)
        .spawn()
}
