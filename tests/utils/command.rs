//! Command setup for integration tests that use the local server.

use assert_cmd::prelude::*;
use std::{net::SocketAddr, process::Command};

/// Point the executable at the loopback server and disable colour.
///
/// # Panics
///
/// Panics when Cargo has not built the executable.
#[must_use]
pub fn vk_cmd(addr: SocketAddr) -> Command {
    let mut cmd = Command::cargo_bin("vk").expect("binary");
    cmd.env("GITHUB_GRAPHQL_URL", format!("http://{addr}/graphql"))
        .env("GITHUB_API_URL", format!("http://{addr}"))
        .env("GITHUB_TOKEN", "dummy")
        .env_remove("VK_WATCH_HOST_CONFIG")
        .env("XDG_CONFIG_HOME", "/nonexistent/vk-test-config")
        .env("NO_COLOR", "1")
        .env("CLICOLOR_FORCE", "0");
    cmd
}
