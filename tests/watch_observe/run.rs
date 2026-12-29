//! Process-level tests for watching an Actions workflow run.

use insta::assert_snapshot;
use rstest::{fixture, rstest};
use serde_json::{Value, json};

use super::stub_github::{RunState, STUB_TOKEN, StubGitHub};
use super::watch_support::{WatchRun, WatchSandbox, field};
use super::{HEAD, Harness, without_timestamp};

/// The workflow run these tests watch.
const RUN_URL: &str = "https://github.com/leynos/example/actions/runs/42";

/// The run on `attempt` in the given status and conclusion.
fn run_state<'a>(attempt: u64, status: &'a str, conclusion: Option<&'a str>) -> RunState<'a> {
    RunState {
        head: HEAD,
        attempt,
        status,
        conclusion,
    }
}

/// Run `vk watch` on the workflow run with extra `options`.
fn watch_run(harness: &Harness, options: &[&str]) -> WatchRun {
    let arguments: Vec<&str> = ["watch", RUN_URL]
        .into_iter()
        .chain(options.iter().copied())
        .collect();
    harness.sandbox.run(&arguments)
}

/// A stub whose run is seen running once and then passes on attempt 2, with
/// a `lint` job that fails although the workflow allows it to.
#[fixture]
fn passing_run() -> std::io::Result<Harness> {
    let sandbox = WatchSandbox::new();
    let github = StubGitHub::start()?;
    github.configure(&sandbox);
    github.enqueue_run(
        &run_state(2, "in_progress", None),
        &[
            ("build", "completed", Some("success")),
            ("lint", "in_progress", None),
        ],
    );
    github.enqueue_run(
        &run_state(2, "completed", Some("success")),
        &[
            ("build", "completed", Some("success")),
            ("lint", "completed", Some("failure")),
        ],
    );
    Ok(Harness { sandbox, github })
}

/// A stub whose run is re-run while it is being watched.
#[fixture]
fn rerun_while_watched() -> std::io::Result<Harness> {
    let sandbox = WatchSandbox::new();
    let github = StubGitHub::start()?;
    github.configure(&sandbox);
    github.enqueue_run(
        &run_state(1, "in_progress", None),
        &[("build", "in_progress", None)],
    );
    github.enqueue_run(
        &run_state(2, "completed", Some("success")),
        &[("build", "completed", Some("success"))],
    );
    Ok(Harness { sandbox, github })
}

#[rstest]
fn a_run_that_passes_exits_zero_and_names_its_attempt(passing_run: std::io::Result<Harness>) {
    let passing_run = passing_run.expect("initialize watch fixture");
    let run = watch_run(&passing_run, &["--json", "--timeout", "30s"]);

    assert_eq!(run.code, 0, "the run passed: {run:?}");
    assert_eq!(
        run.stderr, "",
        "a completed observation writes nothing to stderr"
    );
    let document = run.stdout_document();
    assert_eq!(
        (
            document.pointer("/target/run_id"),
            document.pointer("/target/attempt")
        ),
        (Some(&json!("42")), Some(&json!(2))),
        "the result is bound to the run and attempt: {document}"
    );
    assert_snapshot!("watch_run_result_satisfied", without_timestamp(document));
}

#[rstest]
fn a_run_is_read_with_a_token_that_can_only_read_actions(passing_run: std::io::Result<Harness>) {
    let passing_run = passing_run.expect("initialize watch fixture");
    let run = watch_run(&passing_run, &["--json", "--timeout", "30s"]);

    assert_eq!(run.code, 0, "the run passed: {run:?}");
    let requests = passing_run.github.requests();
    let exchange = requests
        .iter()
        .find(|request| request.path.ends_with("/access_tokens"))
        .expect("a token was requested");
    let scope: Value = serde_json::from_str(&exchange.body).expect("token request is JSON");
    assert_eq!(
        scope,
        json!({
            "repositories": ["example"],
            "permissions": { "metadata": "read", "actions": "read" }
        }),
        "a run watch asks for nothing a pull request watch needs"
    );
    let reads: Vec<_> = requests
        .iter()
        .filter(|request| request.path.contains("/actions/runs/"))
        .collect();
    assert_eq!(
        reads.len(),
        5,
        "a pending read, a proposing read, and a confirming read, which finds the run unchanged and reads no jobs: {reads:?}"
    );
    assert!(
        reads
            .iter()
            .all(|request| request.authorization == format!("Bearer {STUB_TOKEN}")),
        "every read presents the installation token: {reads:?}"
    );
    let jobs: Vec<_> = reads
        .iter()
        .filter(|request| request.path.contains("/jobs"))
        .collect();
    assert!(
        !jobs.is_empty()
            && jobs.iter().all(|request| request
                .path
                .starts_with("/repos/leynos/example/actions/runs/42/attempts/2/jobs")),
        "every jobs read is for the pinned attempt: {jobs:?}"
    );
    assert_eq!(
        passing_run.github.graphql_requests(),
        0,
        "a run is not read through GraphQL"
    );
}

#[rstest]
fn a_run_transcript_speaks_of_the_attempt_and_its_jobs(passing_run: std::io::Result<Harness>) {
    let passing_run = passing_run.expect("initialize watch fixture");
    let run = watch_run(&passing_run, &["--timeout", "30s"]);

    assert_eq!(run.code, 0, "the run passed: {run:?}");
    assert_snapshot!("watch_run_human_satisfied", run.stdout);
}

#[rstest]
fn a_rerun_ends_the_watch_as_superseded(rerun_while_watched: std::io::Result<Harness>) {
    let rerun_while_watched = rerun_while_watched.expect("initialize watch fixture");
    let run = watch_run(&rerun_while_watched, &["--json", "--timeout", "30s"]);

    assert_eq!(run.code, 4, "a re-run supersedes the watch: {run:?}");
    assert_eq!(
        run.stdout, "",
        "the pass of a later attempt is not reported"
    );
    let document = run.stderr_document();
    assert_eq!(
        field(&document, "code"),
        "attempt_superseded",
        "unexpected diagnostic: {document}"
    );
}

#[rstest]
#[case::required("--required")]
#[case::follow_head("--follow-head")]
fn pull_request_options_are_refused_before_any_request(
    passing_run: std::io::Result<Harness>,
    #[case] flag: &str,
) {
    let passing_run = passing_run.expect("initialize watch fixture");
    let run = watch_run(&passing_run, &["--json", flag]);

    assert_eq!(run.code, 2, "the option does not apply to a run: {run:?}");
    assert_eq!(run.stdout, "", "a usage error is never a verdict");
    let document = run.stderr_document();
    assert_eq!(
        field(&document, "code"),
        "pull_request_only_option",
        "unexpected diagnostic: {document}"
    );
    assert!(
        passing_run.github.requests().is_empty(),
        "a usage error is reported before any request"
    );
}

#[rstest]
fn a_run_cannot_be_watched_over_an_event_stream(passing_run: std::io::Result<Harness>) {
    let passing_run = passing_run.expect("initialize watch fixture");
    let run = watch_run(&passing_run, &["--json", "--transport", "sse"]);

    assert_eq!(run.code, 5, "no stream covers a workflow run: {run:?}");
    assert_eq!(run.stdout, "", "a refusal is never a verdict");
    let document = run.stderr_document();
    assert_eq!(
        (field(&document, "code"), field(&document, "accepted")),
        (
            &serde_json::json!("transport_unavailable"),
            &serde_json::json!(["auto", "poll"])
        ),
        "the diagnostic names the transports a run accepts: {document}"
    );
    assert!(
        passing_run.github.requests().is_empty(),
        "the refusal happens before any credential is used"
    );
}
