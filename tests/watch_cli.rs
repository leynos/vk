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
fn sandbox() -> WatchSandbox {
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
    sandbox: WatchSandbox,
    #[case] name: &str,
    #[case] arguments: &[&str],
) {
    let run = sandbox.run(arguments);
    assert_eq!(run.code, 2, "usage errors exit 2: {run:?}");
    assert_eq!(run.stdout, "", "a failure writes nothing to stdout");
    let document = run.stderr_document();
    assert_eq!(
        field(&document, "class"),
        "usage",
        "unexpected class: {document}"
    );
    assert_eq!(
        field(&document, "exit_code"),
        2,
        "document repeats the exit code"
    );
    assert!(
        ["not-a-real-token", "carrier-pigeon", "frobnicate"]
            .iter()
            .all(|rejected| !run.stderr.contains(rejected)),
        "a rejected value must not be echoed: {}",
        run.stderr
    );
    let pretty = serde_json::to_string_pretty(&document).expect("document re-serializes");
    assert_snapshot!(format!("watch_usage_{name}"), pretty);
}

#[rstest]
fn a_conflict_names_both_options_and_no_value(sandbox: WatchSandbox) {
    let sha = "1234567890abcdef1234567890abcdef12345678";
    let run = sandbox.run(&[
        "watch",
        PR_URL,
        "--json",
        "--follow-head",
        "--expect-head",
        sha,
    ]);
    assert_eq!(run.code, 2, "a conflict is a usage error: {run:?}");
    let document = run.stderr_document();
    let message = field(&document, "message").as_str().unwrap_or_default();
    assert_eq!(
        field(&document, "code"),
        "argument_conflict",
        "unexpected code: {document}"
    );
    assert!(
        message.contains("--follow-head") && message.contains("--expect-head"),
        "both options are named: {message}"
    );
    assert!(
        !run.stderr.contains(sha),
        "the value is not echoed: {}",
        run.stderr
    );
}

#[rstest]
fn human_usage_errors_keep_exit_code_two(sandbox: WatchSandbox) {
    let run = sandbox.run(&["watch", PR_URL, "--timeout", "0s"]);
    assert_eq!(run.code, 2, "usage errors exit 2 without --json: {run:?}");
    assert_eq!(run.stdout, "", "a failure writes nothing to stdout");
    assert_snapshot!("watch_usage_human_invalid_timeout", run.stderr);
}

#[rstest]
fn human_parse_errors_are_reported_by_clap(sandbox: WatchSandbox) {
    let run = sandbox.run(&["watch", PR_URL, "--transport", "carrier-pigeon"]);
    assert_eq!(run.code, 2, "clap usage errors exit 2: {run:?}");
    assert!(
        run.stderr.contains("possible values: auto, sse, poll"),
        "the human error enumerates accepted values: {}",
        run.stderr
    );
}

#[rstest]
fn help_is_not_machine_framed(sandbox: WatchSandbox) {
    let run = sandbox.run(&["watch", "--json", "--help"]);
    assert_eq!(run.code, 0, "help exits successfully: {run:?}");
    assert!(
        run.stdout.contains("--expect-head"),
        "help text is printed to stdout: {}",
        run.stdout
    );
    assert_eq!(run.stderr, "", "help writes nothing to stderr");
}

#[rstest]
fn a_broken_configuration_file_is_a_usage_error(mut sandbox: WatchSandbox) {
    // The selector names a file that does not exist, which configuration
    // discovery treats as a required candidate.
    sandbox.set_env("VK_CONFIG_PATH", "missing-config.toml");
    let run = sandbox.run(&["watch", PR_URL, "--json"]);
    assert_eq!(run.code, 2, "configuration failures exit 2: {run:?}");
    assert_eq!(run.stdout, "", "a failure writes nothing to stdout");
    let document = run.stderr_document();
    assert_eq!(
        field(&document, "code"),
        "invalid_configuration",
        "unexpected code: {document}"
    );
    assert!(
        !run.stderr.contains("missing-config.toml"),
        "machine output must not quote configuration detail: {}",
        run.stderr
    );
}

#[rstest]
fn the_personal_token_setting_is_never_interpreted(mut sandbox: WatchSandbox) {
    let without = sandbox.run(&["watch", PR_URL, "--json"]);
    // A value no other command would accept: reading it at all is an error.
    cap_std::fs::Dir::open_ambient_dir(sandbox.home(), cap_std::ambient_authority())
        .expect("open the sandbox home")
        .write("vk.toml", "github_token = [\"ghp_personal\"]\n")
        .expect("write the configuration file");
    sandbox.set_env("VK_CONFIG_PATH", "vk.toml");

    let with = sandbox.run(&["watch", PR_URL, "--json"]);

    assert_eq!(
        (with.code, &with.stderr),
        (without.code, &without.stderr),
        "the watch ends as it does when no personal token is configured"
    );
    assert_eq!(
        field(&with.stderr_document(), "code"),
        "host_config_missing",
        "the file is read for this command's settings, and has none: {with:?}"
    );
}

#[rstest]
fn configuration_cannot_change_the_framing(mut sandbox: WatchSandbox) {
    sandbox.set_env("VK_CMDS_WATCH_JSON", "true");
    let run = sandbox.run(&["watch", PR_URL, "--timeout", "0s"]);
    assert_eq!(
        run.code, 2,
        "the invocation is still a usage error: {run:?}"
    );
    assert!(
        run.stderr.starts_with("vk watch: "),
        "an environment variable must not switch on machine framing: {}",
        run.stderr
    );
}

#[rstest]
fn other_commands_keep_their_parse_errors(sandbox: WatchSandbox) {
    let run = sandbox.run(&["pr", "--no-such-flag"]);
    assert_eq!(run.code, 2, "clap usage errors exit 2: {run:?}");
    assert!(
        run.stderr.contains("unexpected argument"),
        "other commands keep clap's own message: {}",
        run.stderr
    );
}

#[cfg(unix)]
#[rstest]
fn rejects_a_group_writable_host_file(sandbox: WatchSandbox) -> std::io::Result<()> {
    use cap_std::fs::{Dir, Permissions, PermissionsExt};
    let dir = Dir::open_ambient_dir(sandbox.home(), cap_std::ambient_authority())?;
    dir.create_dir_all(".config/vk")?;
    dir.write(".config/vk/watch-host.toml", "app_id = 1\n")?;
    dir.set_permissions(".config/vk/watch-host.toml", Permissions::from_mode(0o664))?;
    let run = sandbox.run(&["watch", PR_URL, "--json"]);
    assert_eq!(run.code, 2, "untrusted host settings must fail: {run:?}");
    assert_eq!(
        field(&run.stderr_document(), "code"),
        "host_config_invalid",
        "permissions must reject the host file"
    );
    Ok(())
}

#[rstest]
fn ignores_a_relative_xdg_host_file(mut sandbox: WatchSandbox) -> std::io::Result<()> {
    let dir = cap_std::fs::Dir::open_ambient_dir(sandbox.home(), cap_std::ambient_authority())?;
    dir.create_dir_all("decoy/vk")?;
    dir.write("decoy/vk/watch-host.toml", "invalid TOML")?;
    sandbox.set_env("XDG_CONFIG_HOME", "decoy");
    let run = sandbox.run(&["watch", PR_URL, "--json"]);
    assert_eq!(
        run.code, 2,
        "missing trusted host settings must fail: {run:?}"
    );
    assert_eq!(
        field(&run.stderr_document(), "code"),
        "host_config_missing",
        "the existing relative decoy must be ignored"
    );
    Ok(())
}
