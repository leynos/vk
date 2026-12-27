//! Command setup for integration tests that use the local server.

use std::{net::SocketAddr, process::Command};

/// Point the executable at the loopback server and disable colour.
///
/// Cargo provides this binary path when it builds an integration test.
#[must_use]
pub fn vk_cmd(addr: SocketAddr) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vk"));
    cmd.env("GITHUB_GRAPHQL_URL", format!("http://{addr}/graphql"))
        .env("GITHUB_API_URL", format!("http://{addr}"))
        .env("GITHUB_TOKEN", "dummy")
        .env("NO_COLOR", "1")
        .env("CLICOLOR_FORCE", "0");
    cmd
}
