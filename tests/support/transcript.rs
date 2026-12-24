//! Helpers for reading and asserting GraphQL transcript files in tests.
//!
//! The helpers are included only by the resolve transcript test targets, so
//! they read JSON Lines transcripts and check recorded operations without
//! widening the shared HTTP test utility module.

use assert_cmd::prelude::*;
use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde_json::Value;
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;

/// Build an isolated `vk` command pointed at `addr` with discovery confined to
/// `sandbox`.
///
/// The child starts from an empty environment so host configuration, tokens,
/// and transcript settings cannot leak into the test.
pub fn isolated_vk_command(addr: SocketAddr, sandbox: &Path) -> Command {
    let mut command = Command::cargo_bin("vk").expect("binary");
    command
        .env_clear()
        .env("GITHUB_GRAPHQL_URL", format!("http://{addr}/graphql"))
        .env("GITHUB_API_URL", format!("http://{addr}"))
        .env("GITHUB_TOKEN", "dummy")
        .env("NO_COLOR", "1")
        .env("CLICOLOR_FORCE", "0")
        .env("HOME", sandbox)
        .env("XDG_CONFIG_HOME", sandbox)
        .env("XDG_CONFIG_DIRS", sandbox)
        .current_dir(sandbox);
    command
}

/// Read and parse a GraphQL transcript as JSON Lines.
///
/// Each line written by `--transcript` is one JSON object holding the
/// operation name, HTTP status, request payload, and response excerpt.
///
/// # Panics
///
/// Panics if the transcript cannot be read or contains invalid JSON.
pub fn read_transcript(path: &Path) -> Vec<Value> {
    let name = path.file_name().expect("transcript path has a file name");
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let contents = Dir::open_ambient_dir(parent, ambient_authority())
        .expect("open transcript directory")
        .read_to_string(name)
        .expect("read transcript");
    contents
        .lines()
        .map(|line| serde_json::from_str(line).expect("parse transcript entry"))
        .collect()
}

/// Return whether a transcript file exists at `path`.
pub fn transcript_exists(path: &Path) -> bool {
    let name = path.file_name().expect("transcript path has a file name");
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Dir::open_ambient_dir(parent, ambient_authority()).is_ok_and(|directory| directory.exists(name))
}

/// Assert transcript entries record the expected operations in order.
///
/// # Panics
///
/// Panics when the recorded operations differ from `expected`, or when an
/// entry did not record a `200` HTTP outcome.
pub fn assert_transcript_operations(entries: &[Value], expected: &[&str]) {
    let operations: Vec<&str> = entries
        .iter()
        .map(|entry| {
            entry
                .get("operation")
                .and_then(Value::as_str)
                .expect("transcript entry names its operation")
        })
        .collect();
    assert_eq!(operations, expected, "unexpected transcript operations");
    for entry in entries {
        assert_eq!(
            entry.get("status").and_then(Value::as_u64),
            Some(200),
            "transcript entry must record a successful HTTP outcome: {entry}"
        );
    }
}
