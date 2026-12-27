//! Check workflow-run head validation and job-cache identity.

use super::{HEAD, fetch, fetch_after, job, jobs, run};
use crate::github_app::http::fake::FakeHttp;
use crate::watch::reducer::FetchFailure;
use rstest::rstest;
use serde_json::{Value, json};
use std::time::Duration;

#[rstest]
#[case::short("abc")]
#[case::non_hex("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz")]
#[tokio::test]
async fn refuses_malformed_run_head_before_reading_jobs(#[case] head: &str) {
    let http = FakeHttp::default();
    let mut malformed = run(2, "completed", Some("success"));
    *malformed
        .get_mut("head_sha")
        .expect("run fixture has a head") = json!(head);
    http.reply(200, &malformed);
    let fetched = fetch(&http).await;
    assert_eq!(
        fetched.result.err(),
        Some(FetchFailure::Protocol),
        "malformed run SHA must fail before a snapshot"
    );
    assert_eq!(
        fetched.rest_requests, 1,
        "invalid head must not start a job read"
    );
}

/// Preserve the run attempt and status while varying only the commit.
fn run_with_head(head: &str) -> Value {
    let mut reply = run(1, "in_progress", None);
    *reply.get_mut("head_sha").expect("run fixture has a head") = json!(head);
    reply
}

#[rstest]
#[case::case_only(run_with_head(&HEAD.to_uppercase()), Duration::from_secs(60), 3)]
#[case::changed_commit(run_with_head(&"d".repeat(40)), Duration::from_secs(60), 4)]
#[case::unchanged(run(1, "in_progress", None), Duration::from_secs(60), 3)]
#[case::unchanged_for_long(run(1, "in_progress", None), Duration::from_secs(300), 4)]
#[case::finished(run(1, "completed", Some("success")), Duration::from_secs(60), 4)]
#[tokio::test]
async fn jobs_are_read_again_only_when_the_run_changes_or_they_are_old(
    #[case] second: Value,
    #[case] pause: Duration,
    #[case] requests: u32,
) {
    let http = FakeHttp::default();
    let listed = [job("build", "in_progress", None)];
    http.reply(200, &run(1, "in_progress", None))
        .reply(200, &jobs(1, &listed))
        .reply(200, &second)
        .reply(200, &jobs(1, &listed));

    let fetched = fetch_after(&http, &[Duration::ZERO, pause]).await;

    let snapshot = fetched.result.expect("the run is read");
    assert_eq!(
        (fetched.rest_requests, snapshot.jobs.len()),
        (requests, 1),
        "an unchanged tick reads the run alone, and the jobs it shows are kept"
    );
}
