//! Process-level tests for the `vk watch` command contract, and for the
//! `vk context` document that describes it.
//!
//! These exercise the boundary that owns the promise: the executable's exit
//! code and the bytes on each stream, for invocations that are rejected
//! before any network request.

use insta::assert_snapshot;
use rstest::{fixture, rstest};

#[path = "support/watch/mod.rs"]
mod watch_support;
use watch_support::{PR_URL, WatchSandbox, field};

#[path = "watch_cli/context.rs"]
mod context;

#[fixture]
fn sandbox() -> std::io::Result<WatchSandbox> {
    WatchSandbox::new()
}

#[rstest]
#[case::zero_timeout("invalid_timeout", &["watch", PR_URL, "--json", "--timeout", "0s"])]
#[case::malformed_timeout("malformed_timeout", &["watch", PR_URL, "--json", "--timeout", "soon"])]
#[case::not_a_url("invalid_target", &["watch", "leynos/example#7", "--json"])]
#[case::issue_url(
    "unsupported_resource",
    &["watch", "https://github.com/leynos/example/issues/7", "--json"]
)]
#[case::short_sha("invalid_expect_head", &["watch", PR_URL, "--json", "--expect-head", "abc123"])]
#[case::limit("invalid_limit", &["watch", PR_URL, "--json", "--limit", "500"])]
#[case::personal_token(
    "personal_token_conflict",
    &["--github-token", "not-a-real-token", "watch", PR_URL, "--json"]
)]
#[case::bad_enum("invalid_transport", &["watch", PR_URL, "--json", "--transport", "carrier-pigeon"])]
#[case::unknown_flag("unknown_argument", &["watch", PR_URL, "--json", "--frobnicate"])]
#[case::missing_target("missing_target", &["watch", "--json"])]
fn usage_errors_are_machine_framed(
    #[from(sandbox)] sandbox_result: std::io::Result<WatchSandbox>,
    #[case] name: &str,
    #[case] arguments: &[&str],
) -> anyhow::Result<()> {
    let sandbox = sandbox_result?;
    let run = sandbox.run(arguments)?;
    anyhow::ensure!(run.code == 2, "usage errors exit 2: {run:?}");
    anyhow::ensure!(run.stdout.is_empty(), "a failure writes nothing to stdout");
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "class") == "usage",
        "unexpected class: {document}"
    );
    anyhow::ensure!(
        field(&document, "exit_code") == 2,
        "document repeats the exit code"
    );
    anyhow::ensure!(
        ["not-a-real-token", "carrier-pigeon", "frobnicate"]
            .iter()
            .all(|rejected| !run.stderr.contains(rejected)),
        "a rejected value must not be echoed: {}",
        run.stderr
    );
    let pretty = serde_json::to_string_pretty(&document).expect("document re-serializes");
    assert_snapshot!(format!("watch_usage_{name}"), pretty);
    Ok(())
}

#[rstest]
fn a_conflict_names_both_options_and_no_value(
    #[from(sandbox)] sandbox_result: std::io::Result<WatchSandbox>,
) -> anyhow::Result<()> {
    let sandbox = sandbox_result?;
    let sha = "1234567890abcdef1234567890abcdef12345678";
    let run = sandbox.run(&[
        "watch",
        PR_URL,
        "--json",
        "--follow-head",
        "--expect-head",
        sha,
    ])?;
    anyhow::ensure!(run.code == 2, "a conflict is a usage error: {run:?}");
    let document = run.stderr_document();
    let message = field(&document, "message").as_str().unwrap_or_default();
    anyhow::ensure!(
        field(&document, "code") == "argument_conflict",
        "unexpected code: {document}"
    );
    anyhow::ensure!(
        message.contains("--follow-head") && message.contains("--expect-head"),
        "both options are named: {message}"
    );
    anyhow::ensure!(
        !run.stderr.contains(sha),
        "the value is not echoed: {}",
        run.stderr
    );
    Ok(())
}

#[rstest]
fn human_usage_errors_keep_exit_code_two(
    #[from(sandbox)] sandbox_result: std::io::Result<WatchSandbox>,
) -> anyhow::Result<()> {
    let sandbox = sandbox_result?;
    let run = sandbox.run(&["watch", PR_URL, "--timeout", "0s"])?;
    anyhow::ensure!(run.code == 2, "usage errors exit 2 without --json: {run:?}");
    anyhow::ensure!(run.stdout.is_empty(), "a failure writes nothing to stdout");
    assert_snapshot!("watch_usage_human_invalid_timeout", run.stderr);
    Ok(())
}

#[rstest]
#[case::watch(&["watch", PR_URL, "--transport", "carrier-pigeon"], "possible values: auto, sse, poll")]
#[case::other_command(&["pr", "--no-such-flag"], "unexpected argument")]
fn human_parse_errors_are_reported_by_clap(
    #[from(sandbox)] sandbox_result: std::io::Result<WatchSandbox>,
    #[case] arguments: &[&str],
    #[case] expected: &str,
) -> anyhow::Result<()> {
    let run = sandbox_result?.run(arguments)?;
    anyhow::ensure!(run.code == 2, "clap usage errors exit 2: {run:?}");
    anyhow::ensure!(
        run.stderr.contains(expected),
        "expected clap diagnostic {expected:?} in {}",
        run.stderr
    );
    Ok(())
}

#[rstest]
fn help_is_not_machine_framed(
    #[from(sandbox)] sandbox_result: std::io::Result<WatchSandbox>,
) -> anyhow::Result<()> {
    let sandbox = sandbox_result?;
    let run = sandbox.run(&["watch", "--json", "--help"])?;
    anyhow::ensure!(run.code == 0, "help exits successfully: {run:?}");
    anyhow::ensure!(
        run.stdout.contains("--expect-head"),
        "help text is printed to stdout: {}",
        run.stdout
    );
    anyhow::ensure!(run.stderr.is_empty(), "help writes nothing to stderr");
    Ok(())
}

#[rstest]
fn a_broken_configuration_file_is_a_usage_error(
    #[from(sandbox)] sandbox_result: std::io::Result<WatchSandbox>,
) -> anyhow::Result<()> {
    let mut sandbox = sandbox_result?;
    // The selector names a file that does not exist, which configuration
    // discovery treats as a required candidate.
    sandbox.set_env("VK_CONFIG_PATH", "missing-config.toml");
    let run = sandbox.run(&["watch", PR_URL, "--json"])?;
    anyhow::ensure!(run.code == 2, "configuration failures exit 2: {run:?}");
    anyhow::ensure!(run.stdout.is_empty(), "a failure writes nothing to stdout");
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "invalid_configuration",
        "unexpected code: {document}"
    );
    anyhow::ensure!(
        !run.stderr.contains("missing-config.toml"),
        "machine output must not quote configuration detail: {}",
        run.stderr
    );
    Ok(())
}

#[rstest]
fn the_personal_token_setting_is_never_interpreted(
    #[from(sandbox)] sandbox_result: std::io::Result<WatchSandbox>,
) -> anyhow::Result<()> {
    let mut sandbox = sandbox_result?;
    let without = sandbox.run(&["watch", PR_URL, "--json"])?;
    // A value no other command would accept: reading it at all is an error.
    cap_std::fs::Dir::open_ambient_dir(sandbox.home(), cap_std::ambient_authority())?
        .write("vk.toml", "github_token = [\"ghp_personal\"]\n")?;
    sandbox.set_env("VK_CONFIG_PATH", "vk.toml");

    let with = sandbox.run(&["watch", PR_URL, "--json"])?;

    anyhow::ensure!(
        (with.code, &with.stderr) == (without.code, &without.stderr),
        "the watch ends as it does when no personal token is configured"
    );
    anyhow::ensure!(
        field(&with.stderr_document(), "code") == "host_config_missing",
        "the file is read for this command's settings, and has none: {with:?}"
    );
    Ok(())
}

#[rstest]
fn configuration_cannot_change_the_framing(
    #[from(sandbox)] sandbox_result: std::io::Result<WatchSandbox>,
) -> anyhow::Result<()> {
    let mut sandbox = sandbox_result?;
    sandbox.set_env("VK_CMDS_WATCH_JSON", "true");
    let run = sandbox.run(&["watch", PR_URL, "--timeout", "0s"])?;
    anyhow::ensure!(
        run.code == 2,
        "the invocation is still a usage error: {run:?}"
    );
    anyhow::ensure!(
        run.stderr.starts_with("vk watch: "),
        "an environment variable must not switch on machine framing: {}",
        run.stderr
    );
    Ok(())
}
