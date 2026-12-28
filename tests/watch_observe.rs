//! Process-level tests for `vk watch` observing a pull request.
//!
//! The real binary runs against a loopback stand-in for the GitHub API, so
//! these cover the whole path: host configuration, key loading, JWT signing,
//! the token exchange, paged GraphQL reads, verification, framing, and exit
//! codes. No test can reach GitHub: the sandbox clears the environment and
//! the host configuration names only the stub.

use insta::assert_snapshot;
use rstest::{fixture, rstest};
use serde_json::{Value, json};

#[path = "support/watch/stub_github.rs"]
mod stub_github;
#[path = "support/watch/mod.rs"]
mod watch_support;
use stub_github::{STUB_TOKEN, StubGitHub};
use watch_support::{PR_URL, WatchRun, WatchSandbox, field};

#[path = "watch_observe/events.rs"]
mod events;
#[path = "watch_observe/quota.rs"]
mod quota;
#[path = "watch_observe/required.rs"]
mod required;
#[path = "watch_observe/revision.rs"]
mod revision;
#[path = "watch_observe/run.rs"]
mod run;
#[path = "watch_observe/stream.rs"]
mod stream;

/// Head commit the stub reports unless a test says otherwise.
const HEAD: &str = "1111111111111111111111111111111111111111";
/// A different commit.
const OTHER: &str = "2222222222222222222222222222222222222222";
/// A value that looks like a personal token; it must never be sent.
const PERSONAL_TOKEN: &str = "ghp_personalTokenExample";

/// A sandbox whose host configuration points at a running stub.
struct Harness {
    /// Sandbox the binary runs in.
    sandbox: WatchSandbox,
    /// Stand-in for the GitHub API.
    github: StubGitHub,
}

impl Harness {
    /// Run `vk watch` on the standard pull request with extra `options`.
    fn watch(&self, options: &[&str]) -> std::io::Result<WatchRun> {
        let arguments: Vec<&str> = ["watch", PR_URL]
            .into_iter()
            .chain(options.iter().copied())
            .collect();
        self.sandbox.run(&arguments)
    }
}

#[fixture]
fn harness() -> std::io::Result<Harness> {
    let sandbox = WatchSandbox::new()?;
    let github = StubGitHub::start()?;
    github.configure(&sandbox)?;
    Ok(Harness { sandbox, github })
}

/// Replace the wall-clock timestamp so that a document can be snapshotted.
fn without_timestamp(mut document: Value) -> String {
    if let Some(observed_at) = document.get_mut("observed_at") {
        assert!(
            observed_at.as_str().is_some_and(|text| text.ends_with('Z')),
            "observed_at must be a UTC timestamp: {observed_at}"
        );
        *observed_at = json!("[observed_at]");
    }
    serde_json::to_string_pretty(&document).expect("document renders")
}

#[rstest]
fn checks_that_pass_exit_zero_with_one_result_document(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(&["--json", "--timeout", "30s"])?;

    anyhow::ensure!(run.code == 0, "a satisfied verdict exits with 0: {run:?}");
    anyhow::ensure!(
        run.stderr.is_empty(),
        "a completed observation writes nothing to stderr"
    );
    assert_snapshot!(
        "watch_result_satisfied",
        without_timestamp(run.stdout_document())
    );
    let requests = harness.github.requests();
    anyhow::ensure!(
        requests
            .iter()
            .filter(|request| request.path == "/graphql")
            .all(|request| request.authorization == format!("Bearer {STUB_TOKEN}")),
        "every read presents the installation token: {requests:?}"
    );
    anyhow::ensure!(
        !run.stdout.contains(STUB_TOKEN),
        "the installation token must not appear in output"
    );
    let exchange = requests
        .iter()
        .find(|request| request.path.ends_with("/access_tokens"))
        .expect("a token was requested");
    let scope: Value = serde_json::from_str(&exchange.body).expect("token request is JSON");
    anyhow::ensure!(
        scope
            == json!({
                "repositories": ["example"],
                "permissions": {
                    "metadata": "read",
                    "contents": "read",
                    "pull_requests": "read",
                    "checks": "read",
                    "statuses": "read"
                }
            }),
        "the token is narrowed to the watched repository and read-only permissions"
    );
    Ok(())
}

#[rstest]
fn a_failure_on_a_later_page_fails_the_verdict(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    for _ in 0..2 {
        harness.github.enqueue_page(
            HEAD,
            &[("build", "COMPLETED", Some("SUCCESS"))],
            Some("cursor-1"),
        );
        harness
            .github
            .enqueue_checks(HEAD, &[("deploy-check", "COMPLETED", Some("FAILURE"))]);
    }

    let run = harness.watch(&["--json", "--timeout", "30s"])?;

    anyhow::ensure!(run.code == 1, "failed checks exit with 1: {run:?}");
    let document = run.stdout_document();
    anyhow::ensure!(
        field(&document, "verdict") == "failed",
        "unexpected verdict: {document}"
    );
    anyhow::ensure!(
        document.pointer("/check_items/items/0/name") == Some(&json!("deploy-check")),
        "the failure from the second page is reported first: {document}"
    );
    anyhow::ensure!(
        document.pointer("/counts")
            == Some(&json!({
                "satisfied": 1, "failed": 1, "pending": 0, "unknown": 0, "failed_required": 0
            })),
        "both pages are counted: {document}"
    );
    Ok(())
}

#[rstest]
#[case::expected_head_differs(&[(OTHER, "COMPLETED", Some("SUCCESS"))], &["--expect-head", HEAD])]
#[case::head_moves_while_watching(
    &[(HEAD, "IN_PROGRESS", None), (OTHER, "COMPLETED", Some("SUCCESS"))],
    &[]
)]
fn a_moved_head_is_superseded_even_when_it_passes(
    #[from(harness)] harness_result: std::io::Result<Harness>,
    #[case] reads: &[(&str, &str, Option<&str>)],
    #[case] options: &[&str],
) -> anyhow::Result<()> {
    let harness = harness_result?;
    for (head, status, conclusion) in reads {
        harness
            .github
            .enqueue_checks(head, &[("build", status, *conclusion)]);
    }
    let arguments: Vec<&str> = ["--json", "--timeout", "30s"]
        .into_iter()
        .chain(options.iter().copied())
        .collect();

    let run = harness.watch(&arguments)?;

    anyhow::ensure!(run.code == 4, "a superseded head exits with 4: {run:?}");
    anyhow::ensure!(
        run.stdout.is_empty(),
        "no result document is written for another revision"
    );
    assert_snapshot!(
        "watch_superseded",
        serde_json::to_string_pretty(&run.stderr_document()).expect("document renders")
    );
    Ok(())
}

#[rstest]
fn a_personal_token_in_the_environment_is_never_sent(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let mut harness = harness_result?;
    harness.sandbox.set_env("GITHUB_TOKEN", PERSONAL_TOKEN);
    harness.sandbox.set_env("VK_GITHUB_TOKEN", PERSONAL_TOKEN);
    harness.github.fail_installation_lookup(404);

    let run = harness.watch(&["--json", "--timeout", "30s"])?;

    anyhow::ensure!(
        run.code == 3,
        "an App that is not installed exits with 3: {run:?}"
    );
    anyhow::ensure!(run.stdout.is_empty(), "nothing is written to stdout");
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "app_not_installed",
        "unexpected diagnostic: {document}"
    );
    let requests = harness.github.requests();
    anyhow::ensure!(
        requests.len() == 1,
        "only the installation lookup is attempted: {requests:?}"
    );
    anyhow::ensure!(
        requests
            .iter()
            .all(|request| !request.authorization.contains(PERSONAL_TOKEN)),
        "watch must not fall back to a personal token: {requests:?}"
    );
    anyhow::ensure!(harness.github.graphql_requests() == 0, "no checks are read");
    Ok(())
}

#[rstest]
fn the_deadline_exits_with_the_last_observation(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);

    let run = harness.watch(&["--json", "--timeout", "3s"])?;

    anyhow::ensure!(run.code == 8, "an expired deadline exits with 8: {run:?}");
    anyhow::ensure!(run.stdout.is_empty(), "a timeout is not a result");
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "timeout",
        "unexpected diagnostic: {document}"
    );
    anyhow::ensure!(
        document.pointer("/last_observation/blocking") == Some(&json!("checks_pending")),
        "the blocking reason is reported: {document}"
    );
    anyhow::ensure!(
        document.pointer("/last_observation/head_sha") == Some(&json!(HEAD)),
        "the last observed revision is reported: {document}"
    );
    Ok(())
}

#[rstest]
fn the_human_transcript_goes_to_stdout(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "QUEUED", None)]);
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("FAILURE"))]);

    let run = harness.watch(&["--timeout", "30s"])?;

    anyhow::ensure!(
        run.code == 1,
        "the exit code does not depend on framing: {run:?}"
    );
    anyhow::ensure!(
        run.stderr.is_empty(),
        "a completed observation writes nothing to stderr"
    );
    let transcript = regex::Regex::new(r"read \d+s ago")
        .expect("valid pattern")
        .replace_all(&run.stdout, "read [age] ago");
    assert_snapshot!("watch_human_failed", transcript);
    Ok(())
}

#[test]
fn missing_host_configuration_is_a_usage_error() -> anyhow::Result<()> {
    let sandbox = WatchSandbox::new()?;

    let run = sandbox.run(&["watch", PR_URL, "--json"])?;

    anyhow::ensure!(run.code == 2, "missing configuration exits with 2: {run:?}");
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "host_config_missing",
        "unexpected diagnostic: {document}"
    );
    anyhow::ensure!(
        field(&document, "message")
            .as_str()
            .is_some_and(|message| message.contains("watch-host.toml")),
        "the message names the file to create: {document}"
    );
    Ok(())
}

#[cfg(unix)]
#[rstest]
fn an_interrupt_exits_with_130_and_one_diagnostic(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let harness = harness_result?;

    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    let child = harness
        .sandbox
        .command(&["watch", PR_URL, "--json", "--timeout", "60s"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Wait until the watch is demonstrably observing before interrupting it.
    let started = Instant::now();
    while harness.github.graphql_requests() == 0 {
        anyhow::ensure!(
            started.elapsed() < Duration::from_secs(20),
            "vk never read the checks"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let interrupted = std::process::Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()?;
    anyhow::ensure!(interrupted.success(), "the interrupt is delivered");

    let run = WatchRun::from_output(child.wait_with_output()?);

    anyhow::ensure!(
        run.code == 130,
        "an interrupted watch exits with 130: {run:?}"
    );
    anyhow::ensure!(
        run.stdout.is_empty(),
        "an interrupted watch writes no result"
    );
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "interrupted",
        "unexpected diagnostic: {document}"
    );
    Ok(())
}
