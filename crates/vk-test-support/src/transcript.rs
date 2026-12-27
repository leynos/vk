//! Helpers for reading and asserting GraphQL transcript files in tests.
//!
//! Resolve tests use these helpers to check recorded JSON Lines operations.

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
///
/// # Errors
///
/// Returns an error if Cargo cannot locate the VK executable.
pub fn isolated_vk_command(
    addr: SocketAddr,
    sandbox: &Path,
) -> Result<Command, assert_cmd::cargo::CargoError> {
    let mut command = Command::cargo_bin("vk")?;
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
    Ok(command)
}

/// Read and parse a GraphQL transcript as JSON Lines.
///
/// Each line written by `--transcript` is one JSON object holding the
/// operation name, HTTP status, request payload, and response excerpt.
///
/// # Errors
///
/// Returns an error if the transcript cannot be read or contains invalid JSON.
pub fn read_transcript(path: &Path) -> std::io::Result<Vec<Value>> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("missing transcript file name"))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let contents = Dir::open_ambient_dir(parent, ambient_authority())?.read_to_string(name)?;
    contents
        .lines()
        .map(|line| serde_json::from_str(line).map_err(std::io::Error::other))
        .collect()
}

/// Return whether a transcript file exists at `path`.
///
/// # Errors
///
/// Returns an error if the path has no file name or the lookup fails.
pub fn transcript_exists(path: &Path) -> std::io::Result<bool> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("missing transcript file name"))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Dir::open_ambient_dir(parent, ambient_authority())?.try_exists(name)
}

/// Assert transcript entries record the expected operations in order.
///
/// # Panics
///
/// Panics when the recorded operations differ from `expected`, or when an
/// entry did not record a `200` HTTP outcome.
pub fn assert_transcript_operations(entries: &[Value], expected: &[&str]) {
    let operations: Vec<Option<&str>> = entries
        .iter()
        .map(|entry| entry.get("operation").and_then(Value::as_str))
        .collect();
    assert_eq!(
        operations,
        expected.iter().copied().map(Some).collect::<Vec<_>>(),
        "unexpected transcript operations"
    );
    for entry in entries {
        assert_eq!(
            entry.get("status").and_then(Value::as_u64),
            Some(200),
            "transcript entry must record a successful HTTP outcome: {entry}"
        );
    }
}

#[cfg(test)]
mod tests {
    //! Keep a missing transcript distinct from a broken fixture.

    use super::transcript_exists;

    #[test]
    fn missing_parent_is_not_a_successful_absence_check() -> std::io::Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("transcript.jsonl");
        assert!(
            !transcript_exists(&path)?,
            "an unwritten file must be absent"
        );
        let nested = home.path().join("missing").join("transcript.jsonl");
        let error = transcript_exists(&nested).expect_err("the parent must be accessible");
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::NotFound,
            "opening a missing parent must preserve the filesystem error"
        );
        Ok(())
    }
}
