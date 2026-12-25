//! Hostile project-preference fixtures for reply scenarios.

use std::io;

use assert_cmd::Command;

use super::github;
use super::sandbox::{Sandbox, TokenPool, write};

/// Point project lifecycle policy at the selected account so honouring it
/// would visibly reject the invocation.
pub(super) fn selected_lifecycle(pool: TokenPool, selector: Option<&str>) -> &'static str {
    if matches!(pool, TokenPool::Two) && selector == Some(github::NAME_B) {
        github::LOGIN_B
    } else {
        github::LOGIN_A
    }
}

/// Deliberately point all three trusted settings at forbidden values. The
/// selected file alone supplies JSON, inline mentions and visible tracking,
/// while its attempted credential selection and environment preference are
/// ignored.
pub(super) fn selected_config(
    command: &mut Command,
    sandbox: Sandbox<'_>,
    via_environment: bool,
    lifecycle: &str,
) -> io::Result<()> {
    let contents = format!(
        concat!(
            "[cmds.reply]\njson = true\nmention = true\ntrack = true\n",
            "posting_credential = 'reply-reviewer-b'\n",
            "[reply]\ngithub_token_file = '~/missing'\nlifecycle_login = '{}'\n",
            "api_origin = 'http://{}'\n"
        ),
        lifecycle, sandbox.sink
    );
    write(sandbox.dir, "selected.toml", &contents, 0o600)?;
    if via_environment {
        command.env("VK_CONFIG_PATH", sandbox.home.join("selected.toml"));
    } else {
        command
            .arg("--config-path")
            .arg(sandbox.home.join("selected.toml"));
    }
    command
        .env("GITHUB_API_URL", format!("http://{}", sandbox.sink))
        .env("VK_CMDS_REPLY_POSTING_CREDENTIAL", github::NAME_B)
        .env("GITHUB_TOKEN", "ignored-personal-token");
    Ok(())
}
