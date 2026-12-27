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

#[rstest]
#[case::file(false)]
#[case::environment(true)]
fn workflow_run_ignores_invocation_settings(
    mut sandbox: WatchSandbox,
    #[case] from_environment: bool,
) {
    let args = ["watch", "https://github.com/o/r/actions/runs/1"];
    let baseline = sandbox.run(&args);
    assert!(
        baseline.stderr.contains("host_config_missing"),
        "a workflow run must reach host discovery: {baseline:?}"
    );
    let settings = [
        ("target", "invalid"),
        ("required", "true"),
        ("expect_head", "invalid"),
        ("follow_head", "true"),
        ("json", "true"),
        ("stream", "true"),
        ("no_input", "true"),
    ];
    if from_environment {
        for (key, value) in settings {
            sandbox.set_env(
                &format!("VK_CMDS_WATCH_{}", key.to_ascii_uppercase()),
                value,
            );
        }
    } else {
        let file = concat!(
            "[cmds.watch]\ntarget = 'invalid'\nrequired = true\n",
            "expect_head = 'invalid'\nfollow_head = true\n",
            "json = true\nstream = true\nno_input = true\n",
        );
        cap_std::fs::Dir::open_ambient_dir(sandbox.home(), cap_std::ambient_authority())
            .expect("open sandbox home")
            .write("vk.toml", file)
            .expect("write watch settings");
        sandbox.set_env("VK_CONFIG_PATH", "vk.toml");
    }
    let run = sandbox.run(&args);
    assert_eq!(
        (run.code, run.stdout, run.stderr),
        (baseline.code, baseline.stdout, baseline.stderr),
        "configured invocation fields must leave a workflow run unchanged"
    );
}

#[rstest]
#[case::automatic("automatic")]
#[case::selected("selected")]
#[case::environment("environment")]
fn malformed_required_configuration_does_not_reject_an_invocation(
    mut sandbox: WatchSandbox,
    #[case] source: &str,
) {
    if source == "environment" {
        sandbox.set_env("VK_CMDS_WATCH_REQUIRED", "[true]");
    } else {
        let name = if source == "automatic" {
            ".vk.toml"
        } else {
            "selected.toml"
        };
        cap_std::fs::Dir::open_ambient_dir(sandbox.home(), cap_std::ambient_authority())
            .expect("open the sandbox home")
            .write(name, "[cmds.watch]\nrequired = [true]\n")
            .expect("write malformed watch setting");
        if source == "selected" {
            sandbox.set_env("VK_CONFIG_PATH", name);
        }
    }

    let run = sandbox.run(&["watch", PR_URL, "--json"]);

    assert_eq!(run.code, 2, "host discovery still fails: {run:?}");
    assert_eq!(run.stdout, "", "a diagnostic writes nothing to stdout");
    assert_eq!(
        field(&run.stderr_document(), "code"),
        "host_config_missing",
        "{source} must not fail at watch configuration deserialization"
    );
}
