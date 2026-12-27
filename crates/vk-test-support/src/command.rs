//! Command setup for integration tests that use the local server.

use assert_cmd::prelude::*;
use std::{net::SocketAddr, process::Command};

/// Point the executable at the loopback server and disable colour.
///
/// # Errors
///
/// Returns an error when Cargo has not built the executable.
pub fn vk_cmd(addr: SocketAddr) -> Result<Command, assert_cmd::cargo::CargoError> {
    let mut cmd = Command::cargo_bin("vk")?;
    cmd.env("GITHUB_GRAPHQL_URL", format!("http://{addr}/graphql"))
        .env("GITHUB_API_URL", format!("http://{addr}"))
        .env("GITHUB_TOKEN", "dummy")
        .env("NO_COLOR", "1")
        .env("CLICOLOR_FORCE", "0");
    Ok(cmd)
}
