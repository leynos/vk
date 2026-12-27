//! Verify that destination validation precedes any transcript or network I/O.

use assert_cmd::prelude::*;
use predicates::prelude::*;
use rstest::rstest;
use std::process::Command;

#[rstest]
#[case("GITHUB_GRAPHQL_URL", &["issue", "https://github.com/o/r/issues/1"])]
#[cfg_attr(feature = "unstable-rest-resolve", case("GITHUB_API_URL", &["resolve", "https://github.com/o/r/pull/83#discussion_r1", "-m", "done"]))]
fn refuses_remote_http_before_creating_a_transcript(
    #[case] key: &str,
    #[case] args: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    let sandbox = tempfile::tempdir()?;
    let transcript = sandbox.path().join("requests.jsonl");
    Command::cargo_bin("vk")?
        .env_clear()
        .current_dir(sandbox.path())
        .env("HOME", sandbox.path())
        .env("XDG_CONFIG_HOME", sandbox.path())
        .env("GITHUB_TOKEN", "private-token")
        .env("GITHUB_GRAPHQL_URL", "http://127.0.0.1:1/graphql")
        .env(key, "http://untrusted.example/private-path")
        .arg("--transcript")
        .arg(&transcript)
        .args(args)
        .assert()
        .failure()
        .stdout("")
        .stderr(
            predicate::str::contains("invalid API endpoint")
                .and(predicate::str::contains("private").not()),
        );
    assert!(
        !transcript.try_exists()?,
        "rejected endpoint must precede transcript creation"
    );
    Ok(())
}
