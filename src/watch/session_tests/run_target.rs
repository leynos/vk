//! Session tests for workflow run targets.

use serde_json::{Value, json};

use super::{plan, pretty, run, single_document};
use crate::github_app::auth::fake::FakeProvider;
use crate::github_app::http::fake::FakeHttp;
use crate::watch::diagnostic::DiagnosticClass;
use crate::watch::plan::{OutputMode, WatchPlan};
use crate::watch::snapshot::fixtures::HEAD;

/// Workflow run every session here observes.
const RUN_URL: &str = "https://github.com/octo/widgets/actions/runs/42";

/// A plan for the run at `url`, with machine output when `is_stream`.
fn run_plan(url: &str, is_stream: bool) -> WatchPlan {
    plan(|args| {
        url.clone_into(&mut args.target);
        args.json = is_stream;
        args.stream = is_stream;
    })
}

/// A run reply on `attempt` with the given status and conclusion.
fn run_reply(attempt: u64, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "name": "CI",
        "run_attempt": attempt,
        "status": status,
        "conclusion": conclusion,
        "head_sha": HEAD,
        "html_url": RUN_URL
    })
}

/// A jobs reply holding `build` and `lint` in the given states.
fn jobs_reply(build: (&str, Option<&str>), lint: (&str, Option<&str>)) -> Value {
    let job = |name: &str, (status, conclusion): (&str, Option<&str>)| {
        json!({
            "name": name,
            "status": status,
            "conclusion": conclusion,
            "html_url": format!("{RUN_URL}/job/{name}")
        })
    };
    json!({ "total_count": 2, "jobs": [job("build", build), job("lint", lint)] })
}

/// Script one read of the run: the run, then its jobs.
fn script_read(http: &FakeHttp, run_reply: &Value, jobs_reply: &Value) {
    http.reply(200, run_reply).reply(200, jobs_reply);
}

/// Script a run that is seen running once and then passes, with `lint`
/// failing although it is allowed to.
fn script_pass_with_tolerated_failure(http: &FakeHttp) {
    let passed = ("completed", Some("success"));
    let failed = ("completed", Some("failure"));
    script_read(
        http,
        &run_reply(2, "in_progress", None),
        &jobs_reply(passed, ("in_progress", None)),
    );
    for _read in 0..2 {
        script_read(
            http,
            &run_reply(2, "completed", Some("success")),
            &jobs_reply(passed, failed),
        );
    }
}

#[tokio::test]
async fn a_passing_run_yields_a_result_that_names_the_run_and_attempt() {
    let http = FakeHttp::default();
    script_pass_with_tolerated_failure(&http);

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &run_plan(RUN_URL, false),
        OutputMode::Json,
    )
    .await;

    assert_eq!(ran.result, Ok(0), "the run passed, so the exit code is 0");
    let document = single_document(&ran.stdout);
    assert_eq!(
        document.get("target"),
        Some(&json!({
            "type": "workflow_run",
            "url": RUN_URL,
            "run_id": "42",
            "attempt": 2,
            "state": "success",
            "head_sha": HEAD
        })),
        "a run result carries the run and attempt instead of pull request fields"
    );
    assert_eq!(
        document.get("selection"),
        None,
        "a run has no check selection to report"
    );
    assert_eq!(
        (document.get("verdict"), document.pointer("/counts/failed")),
        (Some(&json!("satisfied")), Some(&json!(1))),
        "the verdict is the run's, even though a job it tolerates failed"
    );
    assert_eq!(
        (
            document.pointer("/requests/rest"),
            document.pointer("/requests/graphql")
        ),
        (Some(&json!(5)), Some(&json!(0))),
        "three reads of the run and two of its jobs, since the verification found the run unchanged; no GraphQL"
    );
    insta::assert_snapshot!("session_run_result_satisfied", pretty(&document));
}

#[tokio::test]
async fn the_human_transcript_of_a_failed_run_lists_its_failed_jobs() {
    let http = FakeHttp::default();
    let failed = ("completed", Some("failure"));
    script_read(
        &http,
        &run_reply(1, "in_progress", None),
        &jobs_reply(("in_progress", None), ("queued", None)),
    );
    for _read in 0..2 {
        script_read(
            &http,
            &run_reply(1, "completed", Some("failure")),
            &jobs_reply(failed, ("completed", Some("skipped"))),
        );
    }

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &run_plan(RUN_URL, false),
        OutputMode::Human,
    )
    .await;

    assert_eq!(ran.result, Ok(1), "a failed run exits with 1");
    insta::assert_snapshot!("session_run_human_failed", ran.stdout);
}

#[tokio::test]
async fn a_run_stream_reports_the_attempt_and_job_changes() {
    let http = FakeHttp::default();
    script_pass_with_tolerated_failure(&http);

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &run_plan(RUN_URL, true),
        OutputMode::Json,
    )
    .await;

    assert_eq!(ran.result, Ok(0), "the run passed");
    let records: Vec<Value> = ran
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is one JSON document"))
        .collect();
    assert_eq!(
        records
            .first()
            .map(|started| (started.pointer("/target/type"), started.get("attempt"))),
        Some((Some(&json!("workflow_run")), Some(&json!(2)))),
        "the stream opens by naming the run and the pinned attempt"
    );
    let changed: Vec<_> = records
        .iter()
        .filter(|record| record.get("event") == Some(&json!("check_changed")))
        .map(|record| {
            (
                record.pointer("/check/name").cloned(),
                record.pointer("/check/kind").cloned(),
                record.get("to").cloned(),
            )
        })
        .collect();
    assert_eq!(
        changed,
        vec![(
            Some(json!("lint")),
            Some(json!("job")),
            Some(json!("failure"))
        )],
        "only the job that changed is reported, as a job"
    );
}

#[tokio::test]
async fn a_rerun_ends_the_watch_as_superseded() {
    let http = FakeHttp::default();
    let running = jobs_reply(("in_progress", None), ("queued", None));
    script_read(&http, &run_reply(1, "in_progress", None), &running);
    script_read(&http, &run_reply(2, "completed", Some("success")), &running);

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &run_plan(RUN_URL, false),
        OutputMode::Json,
    )
    .await;

    let diagnostic = ran.result.expect_err("a re-run is not a verdict");
    assert_eq!(
        (diagnostic.class, diagnostic.code),
        (DiagnosticClass::Superseded, "attempt_superseded"),
        "the pass of attempt 2 is not reported for attempt 1: {diagnostic:?}"
    );
    assert!(
        ran.stdout.is_empty(),
        "no result is written: {:?}",
        ran.stdout
    );
}

#[tokio::test]
async fn an_attempt_named_in_the_url_that_is_no_longer_current_is_superseded() {
    let http = FakeHttp::default();
    let done = ("completed", Some("success"));
    script_read(
        &http,
        &run_reply(2, "completed", Some("success")),
        &jobs_reply(done, done),
    );

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &run_plan(&format!("{RUN_URL}/attempts/1"), false),
        OutputMode::Json,
    )
    .await;

    let diagnostic = ran.result.expect_err("attempt 1 is not what GitHub is on");
    assert_eq!(
        diagnostic.code, "attempt_superseded",
        "a later attempt never answers for the one that was named: {diagnostic:?}"
    );
    assert_eq!(
        diagnostic.message, "the workflow run is on attempt 2, not the pinned attempt 1",
        "the message names both attempts"
    );
}
