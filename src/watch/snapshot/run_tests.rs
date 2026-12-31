//! Tests for reading a workflow run through REST.

use std::time::Duration;

use rstest::rstest;
use serde_json::{Value, json};

use super::{JOBS_PER_PAGE, RunSnapshots};
use crate::watch::api::{ApiClient, ApiOrigin, RequestCounts};
use crate::watch::auth::fake::{FakeProvider, credential};
use crate::watch::budget::fake::OpenBudget;
use crate::watch::clock::fake::FakeClock;
use crate::watch::http::fake::FakeHttp;
use crate::watch::reducer::FetchFailure;
use crate::watch::snapshot::{
    CheckKind, CheckState, Completeness, IncompleteReason, MAX_RECORDS, Snapshot, SnapshotSource,
    Tokens,
};
use crate::watch::target::RunTarget;

/// Commit the scripted run was started for.
const HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";

/// What one read produced and what it cost.
struct Fetched {
    /// The snapshot or classified failure.
    result: Result<Snapshot, FetchFailure>,
    /// REST requests counted.
    rest_requests: u32,
}

/// Read one snapshot of run 42 against `http`.
async fn fetch(http: &FakeHttp) -> Fetched {
    fetch_after(http, &[Duration::ZERO]).await
}

/// Read a snapshot of run 42 after each pause in `pauses`, through one
/// source, and return the last read with what all of them cost.
async fn fetch_after(http: &FakeHttp, pauses: &[Duration]) -> Fetched {
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let clock = FakeClock::new();
    let provider = FakeProvider::issuing("ghs_renewed");
    let target = RunTarget {
        owner: "octo".to_owned(),
        repo: "widgets".to_owned(),
        run_id: 42,
        attempt: None,
    };
    let tokens = Tokens::new(
        &clock,
        &provider,
        target.token_scope(),
        credential("ghs_first", 3600),
    );
    let api = ApiClient::new(http, &origin, &counts, &budget);
    let source = RunSnapshots::new(&target, api, &clock, &tokens);
    let mut result = Err(FetchFailure::Protocol);
    for pause in pauses {
        clock.advance(*pause);
        result = source.fetch().await;
    }
    Fetched {
        result,
        rest_requests: counts.rest(),
    }
}

/// A run reply on `attempt` with the given status and conclusion.
fn run(attempt: u64, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": 42,
        "name": "CI",
        "run_attempt": attempt,
        "status": status,
        "conclusion": conclusion,
        "head_sha": HEAD,
        "html_url": "https://github.com/octo/widgets/actions/runs/42"
    })
}

/// A job with the given name, status, and conclusion.
fn job(name: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "html_url": format!("https://github.com/octo/widgets/actions/runs/42/job/{name}")
    })
}

/// One page of a job collection holding `total` jobs.
fn jobs(total: usize, page: &[Value]) -> Value {
    json!({ "total_count": total, "jobs": page })
}

/// `count` completed jobs named from `first`.
fn passed_jobs(first: usize, count: usize) -> Vec<Value> {
    (first..first + count)
        .map(|index| job(&format!("job-{index}"), "completed", Some("success")))
        .collect()
}

#[tokio::test]
async fn reads_the_run_and_the_jobs_of_its_current_attempt() {
    let http = FakeHttp::default();
    http.reply(200, &run(2, "in_progress", None)).reply(
        200,
        &jobs(
            2,
            &[
                job("build", "completed", Some("success")),
                job("test", "in_progress", None),
            ],
        ),
    );

    let fetched = fetch(&http).await;

    let snapshot = fetched.result.expect("the run is read");
    assert_eq!(
        (snapshot.head_sha.as_str(), snapshot.attempt()),
        (HEAD, Some(2)),
        "the snapshot is bound to the run's commit and attempt"
    );
    let evidence: Vec<_> = snapshot
        .checks()
        .iter()
        .map(|check| (check.name.as_str(), check.kind, check.state))
        .collect();
    assert_eq!(
        evidence,
        vec![("CI", CheckKind::WorkflowRun, CheckState::Pending)],
        "the run itself is the only evidence"
    );
    let listed: Vec<_> = snapshot
        .reported()
        .iter()
        .map(|job| (job.name.as_str(), job.kind, job.state))
        .collect();
    assert_eq!(
        listed,
        vec![
            ("build", CheckKind::Job, CheckState::Success),
            ("test", CheckKind::Job, CheckState::Pending),
        ],
        "the attempt's jobs are listed in GitHub's order"
    );
    assert_eq!(
        snapshot.completeness,
        Completeness::Complete,
        "every job was read"
    );
    assert_eq!(fetched.rest_requests, 2, "both requests are counted");
}

#[tokio::test]
async fn asks_for_the_attempt_the_run_reported_with_the_installation_token() {
    let http = FakeHttp::default();
    http.reply(200, &run(3, "completed", Some("success")))
        .reply(200, &jobs(0, &[]));

    fetch(&http).await.result.expect("the run is read");

    let sent: Vec<_> = http
        .sent()
        .into_iter()
        .map(|request| (request.method, request.url, request.authorization))
        .collect();
    let bearer = "Bearer ghs_first".to_owned();
    assert_eq!(
        sent,
        vec![
            (
                "GET".to_owned(),
                "https://api.github.com/repos/octo/widgets/actions/runs/42".to_owned(),
                bearer.clone()
            ),
            (
                "GET".to_owned(),
                concat!(
                    "https://api.github.com/repos/octo/widgets/actions/runs/42",
                    "/attempts/3/jobs?per_page=100&page=1"
                )
                .to_owned(),
                bearer
            ),
        ],
        "jobs are read for the attempt the run was on, never for the latest"
    );
}

#[rstest]
#[case::passed("completed", Some("success"), CheckState::Success)]
#[case::failed("completed", Some("failure"), CheckState::Failure)]
#[case::cancelled("completed", Some("cancelled"), CheckState::Failure)]
#[case::could_not_start("completed", Some("startup_failure"), CheckState::Failure)]
#[case::awaiting_approval("waiting", None, CheckState::Pending)]
#[case::queued("queued", None, CheckState::Pending)]
#[case::unknown_conclusion("completed", Some("quarantined"), CheckState::Unknown)]
#[tokio::test]
async fn the_run_conclusion_is_classified(
    #[case] status: &str,
    #[case] conclusion: Option<&str>,
    #[case] expected: CheckState,
) {
    let http = FakeHttp::default();
    http.reply(200, &run(1, status, conclusion))
        .reply(200, &jobs(0, &[]));

    let snapshot = fetch(&http).await.result.expect("the run is read");

    assert_eq!(
        snapshot.checks().first().map(|check| check.state),
        Some(expected),
        "unexpected state for {status}/{conclusion:?}"
    );
}

#[tokio::test]
async fn a_run_without_a_name_is_still_evidence() {
    let http = FakeHttp::default();
    let unnamed = json!({
        "run_attempt": 1,
        "status": "completed",
        "conclusion": "success",
        "head_sha": HEAD,
        "name": null
    });
    http.reply(200, &unnamed).reply(200, &jobs(0, &[]));

    let snapshot = fetch(&http).await.result.expect("the run is read");

    assert_eq!(
        snapshot.checks().first().map(|check| check.name.as_str()),
        Some("(workflow run)"),
        "a placeholder names the run"
    );
}

#[tokio::test]
async fn follows_job_pages_until_every_job_is_read() {
    let http = FakeHttp::default();
    http.reply(200, &run(1, "completed", Some("success")))
        .reply(200, &jobs(150, &passed_jobs(0, JOBS_PER_PAGE)))
        .reply(200, &jobs(150, &passed_jobs(JOBS_PER_PAGE, 50)));

    let fetched = fetch(&http).await;

    let snapshot = fetched.result.expect("the run is read");
    assert_eq!(snapshot.reported().len(), 150, "both pages are collected");
    assert_eq!(
        snapshot.completeness,
        Completeness::Complete,
        "the collection is complete once the total is reached"
    );
    assert!(
        http.sent()
            .last()
            .is_some_and(|request| request.url.ends_with("per_page=100&page=2")),
        "the second page is requested by number: {:?}",
        http.sent().last()
    );
    assert_eq!(fetched.rest_requests, 3, "one request per page is counted");
}

#[tokio::test]
async fn a_job_list_that_ends_early_is_read_again_rather_than_trusted() {
    let http = FakeHttp::default();
    http.reply(200, &run(1, "completed", Some("success")))
        .reply(200, &jobs(150, &passed_jobs(0, JOBS_PER_PAGE)))
        .reply(200, &jobs(150, &[]));

    let fetched = fetch(&http).await;

    let snapshot = fetched.result.expect("the run is read");
    assert_eq!(
        snapshot.completeness,
        Completeness::Incomplete(IncompleteReason::InconsistentRead),
        "fewer jobs than GitHub promised is not a complete list"
    );
    assert_eq!(
        fetched.rest_requests, 3,
        "no page is requested after an empty one"
    );
}

#[tokio::test]
async fn stops_collecting_jobs_at_the_bound() {
    let http = FakeHttp::default();
    let total = MAX_RECORDS + JOBS_PER_PAGE;
    http.reply(200, &run(1, "completed", Some("success")));
    for first in (0..MAX_RECORDS).step_by(JOBS_PER_PAGE) {
        http.reply(200, &jobs(total, &passed_jobs(first, JOBS_PER_PAGE)));
    }

    let fetched = fetch(&http).await;

    let snapshot = fetched.result.expect("the run is read");
    assert_eq!(
        snapshot.completeness,
        Completeness::Incomplete(IncompleteReason::CollectionLimit),
        "a truncated job list is never presented as complete"
    );
    assert_eq!(
        snapshot.reported().len(),
        MAX_RECORDS,
        "collection stops at the bound"
    );
}

#[rstest]
#[case::forbidden(403, FetchFailure::AccessDenied)]
#[case::hidden(404, FetchFailure::AccessDenied)]
#[case::server_error(502, FetchFailure::Transient)]
#[case::unexpected(418, FetchFailure::Protocol)]
#[tokio::test]
async fn a_refused_run_read_is_classified(#[case] status: u16, #[case] expected: FetchFailure) {
    let http = FakeHttp::default();
    http.reply(status, &json!({ "message": "no" }));

    let fetched = fetch(&http).await;

    assert_eq!(
        fetched.result,
        Err(expected),
        "unexpected failure for {status}"
    );
    assert_eq!(
        fetched.rest_requests, 1,
        "jobs are not read after a failed run read"
    );
}

#[rstest]
#[case::forbidden(403, FetchFailure::AccessDenied)]
#[case::server_error(500, FetchFailure::Transient)]
#[tokio::test]
async fn a_refused_jobs_read_fails_the_whole_snapshot(
    #[case] status: u16,
    #[case] expected: FetchFailure,
) {
    let http = FakeHttp::default();
    http.reply(200, &run(1, "completed", Some("success")))
        .reply(status, &json!({ "message": "no" }));

    let fetched = fetch(&http).await;

    assert_eq!(
        fetched.result,
        Err(expected),
        "a run is never reported without its jobs"
    );
}

#[rstest]
#[case::run_without_attempt(json!({ "status": "completed", "head_sha": HEAD }))]
#[case::run_without_head(json!({ "run_attempt": 1, "status": "completed" }))]
#[case::not_an_object(json!([1, 2, 3]))]
#[tokio::test]
async fn a_malformed_run_is_a_protocol_error(#[case] body: Value) {
    let http = FakeHttp::default();
    http.reply(200, &body);

    let fetched = fetch(&http).await;

    assert_eq!(
        fetched.result,
        Err(FetchFailure::Protocol),
        "a run that cannot be decoded is never guessed at"
    );
}

#[rstest]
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
        (fetched.rest_requests, snapshot.reported().len()),
        (requests, 1),
        "an unchanged tick reads the run alone, and the jobs it shows are kept"
    );
}
