//! Check rejection of `--http-timeout` and `--connect-timeout` on context,
//! watch, PR, issue and resolve without a REST message before I/O. Exercise the policy owned by
//! `src/dispatch.rs` through the executable.

use assert_cmd::prelude::*;
use predicates::prelude::*;
use rstest::rstest;
use std::process::Command;

#[rstest]
#[case(&["context"])]
#[case(&["watch", "https://github.com/o/r/pull/83"])]
#[case(&["issue", "https://github.com/o/r/issues/1"])]
#[case(&["pr", "https://github.com/o/r/pull/83"])]
#[case(&["resolve", "https://github.com/o/r/pull/83#discussion_r1"])]
fn rejects_unused_timeouts(
    #[case] args: &[&str],
    #[values("--http-timeout", "--connect-timeout")] option: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let sandbox = tempfile::tempdir()?;
    Command::cargo_bin("vk")?
        .env_clear()
        .current_dir(sandbox.path())
        .env("HOME", sandbox.path())
        .env("XDG_CONFIG_HOME", sandbox.path())
        .env("GITHUB_GRAPHQL_URL", "http://127.0.0.1:1/graphql")
        .args([option, "3"])
        .args(args)
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::contains(
            "require reply or a REST resolve message",
        ));
    Ok(())
}
