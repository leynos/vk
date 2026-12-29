//! Tests for snapshots whose checks are the required ones.

use std::cell::{Cell, RefCell};
use std::future::{Future, ready};
use std::time::Duration;

use rstest::rstest;
use serde_json::{Value, json};

use super::{RequiredSnapshots, Requirement};
use crate::github_app::api::{ApiClient, ApiOrigin, RequestCounts};
use crate::github_app::auth::fake::{FakeProvider, credential};
use crate::github_app::budget::fake::OpenBudget;
use crate::github_app::clock::fake::FakeClock;
use crate::github_app::http::fake::FakeHttp;
use crate::watch::plan::CommitSha;
use crate::watch::reducer::{FetchFailure, PolicyLoss};
use crate::watch::snapshot::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, IncompleteReason, PrState, Snapshot,
    SnapshotSource, Tokens,
};
use crate::watch::target::PullRequestTarget;

/// A source that reads `build` in a state the test sets.
struct Observed {
    /// State of the `build` check run.
    build: Cell<CheckState>,
    /// SHA of the base branch.
    base_sha: RefCell<String>,
    /// State of the pull request.
    pr_state: Cell<PrState>,
    /// Whether the read gathered the whole collection.
    completeness: Cell<Completeness>,
}

impl Default for Observed {
    fn default() -> Self {
        Self {
            build: Cell::new(CheckState::Pending),
            base_sha: RefCell::new("b".repeat(40)),
            pr_state: Cell::new(PrState::Open),
            completeness: Cell::new(Completeness::Complete),
        }
    }
}

impl SnapshotSource for &Observed {
    fn fetch(&self) -> impl Future<Output = Result<Snapshot, FetchFailure>> {
        let record = |name: &str, state| CheckRecord {
            name: name.to_owned(),
            kind: CheckKind::CheckRun,
            state,
            url: None,
            app: None,
            app_id: None,
            is_required: None,
        };
        ready(Ok(Snapshot {
            requirements: None,
            head_sha: CommitSha::parse(&"a".repeat(40)).expect("valid test SHA"),
            attempt: None,
            base: Base {
                ref_name: "main".to_owned(),
                sha: Some(CommitSha::parse(&self.base_sha.borrow()).expect("valid base SHA")),
            },
            pr_state: self.pr_state.get(),
            checks: vec![
                record("build", self.build.get()),
                record("optional", CheckState::Failure),
            ],
            jobs: Vec::new(),
            completeness: self.completeness.get(),
            observed_at: chrono::DateTime::UNIX_EPOCH,
        }))
    }
}

/// Everything one wrapped source borrows.
struct Setting {
    /// Scripted GitHub.
    http: FakeHttp,
    /// What is observed on the pull request.
    observed: Observed,
    /// Time source.
    clock: FakeClock,
    /// Token provider.
    provider: FakeProvider,
    /// API origin.
    origin: ApiOrigin,
    /// Request counters.
    counts: RequestCounts,
    /// Request budget.
    budget: OpenBudget,
    /// Watched pull request.
    target: PullRequestTarget,
}

impl Setting {
    /// A setting in which nothing has been scripted.
    fn new() -> Self {
        Self {
            http: FakeHttp::default(),
            observed: Observed::default(),
            clock: FakeClock::new(),
            provider: FakeProvider::issuing("ghs_renewed"),
            origin: ApiOrigin::github(),
            counts: RequestCounts::default(),
            budget: OpenBudget::default(),
            target: PullRequestTarget {
                repository: crate::repo_slug::RepoSlug::new("octo", "widgets")
                    .expect("valid repository"),
                number: crate::identifiers::ResourceNumber::parse(7).expect("valid PR number"),
            },
        }
    }

    /// Script one policy read that requires `contexts`.
    fn require(&self, contexts: &[&str]) {
        let checks: Vec<Value> = contexts
            .iter()
            .map(|context| json!({ "context": context }))
            .collect();
        self.http.reply(
            200,
            &json!([{ "type": "required_status_checks",
                      "parameters": { "required_status_checks": checks } }]),
        );
        self.http
            .reply(404, &json!({ "message": "Branch not protected" }));
    }

    /// Fetch `count` snapshots through one wrapped source, running `between`
    /// after each.
    async fn fetch(
        &self,
        count: usize,
        between: impl Fn(usize),
    ) -> Vec<Result<Snapshot, FetchFailure>> {
        let tokens = Tokens::new(
            &self.clock,
            &self.provider,
            self.target.token_scope(),
            credential("ghs_first", 3600),
        );
        let api = ApiClient::new(&self.http, &self.origin, &self.counts, &self.budget);
        let source = RequiredSnapshots::new(&self.observed, &self.target, api, &tokens);
        let mut results = Vec::new();
        for index in 0..count {
            results.push(source.fetch().await);
            between(index);
        }
        results
    }

    /// Policy reads made so far; each is two requests.
    fn policy_requests(&self) -> usize {
        self.http.sent().len()
    }
}

/// The first of `results`.
fn first(results: &[Result<Snapshot, FetchFailure>]) -> &Result<Snapshot, FetchFailure> {
    results.first().expect("at least one read was made")
}

/// The last of `results`.
fn last(results: &[Result<Snapshot, FetchFailure>]) -> &Result<Snapshot, FetchFailure> {
    results.last().expect("at least one read was made")
}

/// Names, kinds and states of a fetched snapshot's checks.
fn summary(result: &Result<Snapshot, FetchFailure>) -> Vec<(String, CheckKind, CheckState)> {
    let snapshot = result.as_ref().expect("a snapshot is read");
    snapshot
        .checks
        .iter()
        .map(|check| (check.name.clone(), check.kind, check.state))
        .collect()
}

#[tokio::test]
async fn a_snapshot_holds_the_required_checks_and_the_missing_ones() {
    let setting = Setting::new();
    setting.require(&["build", "deploy"]);

    let results = setting.fetch(1, |_| {}).await;

    assert_eq!(
        summary(first(&results)),
        vec![
            ("build".to_owned(), CheckKind::CheckRun, CheckState::Pending),
            (
                "deploy".to_owned(),
                CheckKind::Expected,
                CheckState::Pending
            ),
        ],
        "the optional check is left out and the missing one is expected"
    );
    let named = |context: &str| Requirement {
        context: context.to_owned(),
        app_id: None,
    };
    assert_eq!(
        first(&results)
            .as_ref()
            .map(|snapshot| snapshot.requirements.clone()),
        Ok(Some(vec![named("build"), named("deploy")])),
        "the snapshot says which requirements its evidence was selected by"
    );
}

#[tokio::test]
async fn the_policy_is_remembered_while_the_checks_are_pending() {
    let setting = Setting::new();
    setting.require(&["build"]);

    let results = setting.fetch(3, |_| {}).await;

    assert!(
        results.iter().all(Result::is_ok),
        "every read succeeds: {results:?}"
    );
    assert_eq!(
        setting.policy_requests(),
        2,
        "three pending reads cost one policy read"
    );
}

#[tokio::test]
async fn a_snapshot_that_may_decide_rests_on_a_policy_read_for_it() {
    let setting = Setting::new();
    setting.require(&["build"]);
    // By the time the build has passed, the branch also requires a deploy.
    setting.require(&["build", "deploy"]);

    let results = setting
        .fetch(2, |_| setting.observed.build.set(CheckState::Success))
        .await;

    assert_eq!(
        summary(last(&results)),
        vec![
            ("build".to_owned(), CheckKind::CheckRun, CheckState::Success),
            (
                "deploy".to_owned(),
                CheckKind::Expected,
                CheckState::Pending
            ),
        ],
        "the terminal snapshot is selected with the policy as it is now"
    );
    assert_eq!(setting.policy_requests(), 4, "the policy was read again");
}

#[tokio::test]
async fn a_first_snapshot_that_may_decide_reads_the_policy_once() {
    let setting = Setting::new();
    setting.observed.build.set(CheckState::Success);
    setting.require(&["build"]);

    let results = setting.fetch(1, |_| {}).await;

    assert!(first(&results).is_ok(), "the snapshot is read: {results:?}");
    assert_eq!(
        setting.policy_requests(),
        2,
        "a policy read in this fetch is already current"
    );
}

#[tokio::test]
async fn a_moved_base_or_an_old_policy_is_read_again() {
    let lint = ("lint".to_owned(), CheckKind::Expected, CheckState::Pending);
    let moved = Setting::new();
    moved.require(&["build"]);
    moved.require(&["lint"]);
    let results = moved
        .fetch(2, |_| {
            *moved.observed.base_sha.borrow_mut() = "c".repeat(40);
        })
        .await;
    assert_eq!(
        (moved.policy_requests(), summary(last(&results))),
        (4, vec![lint.clone()]),
        "a policy belongs to the base it was read for, and the new one decides"
    );

    let aged = Setting::new();
    aged.require(&["build"]);
    aged.require(&["lint"]);
    let results = aged
        .fetch(2, |_| aged.clock.advance(Duration::from_secs(301)))
        .await;
    assert_eq!(
        (aged.policy_requests(), summary(last(&results))),
        (4, vec![lint]),
        "a policy is not trusted for long, and the new one decides"
    );
}

#[tokio::test]
async fn a_partial_read_is_handed_on_without_asking_for_the_policy() {
    let setting = Setting::new();
    let partial = Completeness::Incomplete(IncompleteReason::InconsistentRead);
    setting.observed.completeness.set(partial);

    let results = setting.fetch(1, |_| {}).await;

    let snapshot = first(&results).as_ref().expect("the snapshot is read");
    assert_eq!(
        (snapshot.completeness, setting.policy_requests()),
        (partial, 0),
        "the base of a partial read may be wrong, so it selects no policy"
    );
}

#[tokio::test]
async fn a_remembered_policy_is_read_again_once_the_pull_request_is_closed() {
    let setting = Setting::new();
    setting.require(&["build"]);
    setting.require(&["lint"]);

    let results = setting
        .fetch(2, |_| setting.observed.pr_state.set(PrState::Closed))
        .await;

    let names: Vec<String> = summary(last(&results))
        .into_iter()
        .map(|row| row.0)
        .collect();
    assert_eq!(
        names,
        ["lint"],
        "the watch is about to end, and must end on the policy as it is now"
    );
}

#[tokio::test]
async fn a_branch_that_requires_nothing_ends_the_read() {
    let setting = Setting::new();
    setting.http.reply(200, &json!([]));
    setting
        .http
        .reply(404, &json!({ "message": "Branch not protected" }));

    let results = setting.fetch(1, |_| {}).await;

    assert_eq!(
        *first(&results),
        Err(FetchFailure::NoRequiredChecks),
        "an empty policy is its own answer, not success and not all checks"
    );
}

#[tokio::test]
async fn a_policy_that_cannot_be_read_fails_the_read() {
    let setting = Setting::new();
    setting.http.reply(200, &json!([]));
    setting.http.reply(
        403,
        &json!({ "message": "Resource not accessible by integration" }),
    );

    let results = setting.fetch(1, |_| {}).await;

    assert_eq!(
        *first(&results),
        Err(FetchFailure::Requirements(
            PolicyLoss::ProtectionInaccessible
        )),
        "the snapshot is not handed over with all observed checks instead"
    );
}

#[rstest]
#[case::merged(PrState::Merged)]
#[case::closed(PrState::Closed)]
#[tokio::test]
async fn a_pull_request_that_is_not_open_is_still_held_to_the_policy(#[case] state: PrState) {
    let setting = Setting::new();
    setting.observed.pr_state.set(state);
    setting.observed.build.set(CheckState::Success);
    setting.require(&["build"]);

    let results = setting.fetch(1, |_| {}).await;

    let snapshot = first(&results).as_ref().expect("the snapshot is read");
    let names: Vec<&str> = snapshot
        .checks
        .iter()
        .map(|check| check.name.as_str())
        .collect();
    assert_eq!(
        (snapshot.pr_state, names),
        (state, vec!["build"]),
        "a verdict called required must not count an optional check of a merged pull request"
    );
}
