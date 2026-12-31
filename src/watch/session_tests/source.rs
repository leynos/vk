//! A session consumes a supplied evidence reader without constructing one.

use std::cell::Cell;
use std::future::{Future, pending};
use std::pin::pin;

use chrono::{DateTime, Utc};

use super::{host, plan};
use crate::watch::api::{ApiClient, RequestCounts};
use crate::watch::auth::fake::{FakeProvider, credential};
use crate::watch::budget::fake::{FakeCapability, OpenBudget};
use crate::watch::clock::fake::FakeClock;
use crate::watch::http::fake::FakeHttp;
use crate::watch::output::human::NoProgress;
use crate::watch::reducer::{FetchFailure, Outcome, Verdict};
use crate::watch::session::{Reporting, Session};
use crate::watch::snapshot::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, Evidence, PrState, Snapshot,
    SnapshotSource, Tokens,
};
use crate::watch::stream::Listener;

/// Return the same complete result on the candidate and verification reads.
struct FixedSource {
    snapshot: Snapshot,
    reads: Cell<usize>,
}

impl SnapshotSource for FixedSource {
    fn fetch(&self) -> impl Future<Output = Result<Snapshot, FetchFailure>> {
        self.reads.set(self.reads.get() + 1);
        std::future::ready(Ok(self.snapshot.clone()))
    }
}

/// A completed pull request with one passing check.
fn passing_snapshot() -> Snapshot {
    Snapshot {
        head_sha: "a".repeat(40),
        base: Base::default(),
        pr_state: PrState::Open,
        evidence: Evidence::PullRequest(vec![CheckRecord {
            name: "build".to_owned(),
            kind: CheckKind::CheckRun,
            state: CheckState::Success,
            url: None,
            app: None,
            app_id: None,
            is_required: None,
        }]),
        requirements: None,
        completeness: Completeness::Complete,
        observed_at: DateTime::<Utc>::UNIX_EPOCH,
    }
}

#[tokio::test]
async fn session_uses_the_injected_source_for_both_reads() {
    let plan = plan(|_| {});
    let host = host();
    let clock = FakeClock::new();
    let provider = FakeProvider::issuing("ghs_renewed");
    let tokens = Tokens::new(
        &clock,
        &provider,
        plan.token_scope(),
        credential("ghs_initial", 3600),
    );
    let source = FixedSource {
        snapshot: passing_snapshot(),
        reads: Cell::new(0),
    };
    let http = FakeHttp::default();
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let capability = FakeCapability::default();
    let listener = Listener {
        api: ApiClient::new(&http, &host.api_origin, &counts, &budget),
        tokens: &tokens,
        clock: &clock,
        capability: &capability,
        installation_id: tokens.credential.borrow().installation_id,
        resource_url: plan.target.url(),
    };
    let session = Session {
        plan: &plan,
        host: &host,
        clock: &clock,
        source: &source,
        listener,
    };
    let mut cancel = pin!(pending());
    let mut sink = NoProgress;

    let observation = session
        .observe_target(Reporting {
            cancel: cancel.as_mut(),
            sink: &mut sink,
        })
        .await;

    assert!(
        matches!(
            observation.outcome,
            Outcome::Completed {
                verdict: Verdict::Satisfied,
                ..
            }
        ),
        "the injected passing snapshot supplies the verified verdict"
    );
    assert_eq!(
        source.reads.get(),
        2,
        "candidate and verification use the injected reader"
    );
    assert!(
        http.sent().is_empty(),
        "no concrete HTTP snapshot adapter was constructed"
    );
}

#[rstest::rstest]
#[case::required(true, Verdict::Satisfied, vec!["build"])]
#[case::all(false, Verdict::Failed, vec!["build", "optional"])]
#[tokio::test]
async fn assembled_reader_selects_the_session_evidence(
    #[case] required: bool,
    #[case] expected_verdict: Verdict,
    #[case] expected_names: Vec<&str>,
) {
    let plan = plan(|args| args.required = required);
    let host = host();
    let clock = FakeClock::new();
    let provider = FakeProvider::issuing("ghs_renewed");
    let tokens = Tokens::new(
        &clock,
        &provider,
        plan.token_scope(),
        credential("ghs_initial", 3600),
    );
    let http = FakeHttp::default();
    let reply = super::page(
        super::HEAD,
        super::HEAD,
        &super::json!([
            super::check_run("build", "COMPLETED", Some("SUCCESS")),
            super::check_run("optional", "COMPLETED", Some("FAILURE"))
        ]),
        None,
    );
    for _ in 0..2 {
        http.reply(200, &reply);
        if required {
            http.reply(
                200,
                &super::json!([{
                    "type": "required_status_checks",
                    "parameters": {"required_status_checks": [{"context": "build"}]}
                }]),
            );
            http.reply(404, &super::json!({"message": "Branch not protected"}));
        }
    }
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let capability = FakeCapability::default();
    let sources = crate::watch::entry::sources::Sources {
        http: &http,
        host: &host,
        counts: &counts,
        budget: &budget,
    };
    let reader = sources.reader(&plan, &clock, &tokens);
    let first = reader
        .fetch()
        .await
        .expect("assembled source fetches evidence");
    assert_eq!(
        first
            .checks()
            .iter()
            .map(|check| check.name.as_str())
            .collect::<Vec<_>>(),
        expected_names,
        "source passes only selected evidence to observation"
    );
    // Refill the candidate read consumed above before session verification.
    http.reply(200, &reply);
    if required {
        http.reply(200, &super::json!([{"type": "required_status_checks", "parameters": {"required_status_checks": [{"context": "build"}]}}]));
        http.reply(404, &super::json!({"message": "Branch not protected"}));
    }
    let listener = Listener {
        api: sources.api(),
        tokens: &tokens,
        clock: &clock,
        capability: &capability,
        installation_id: tokens.credential.borrow().installation_id,
        resource_url: plan.target.url(),
    };
    let session = Session {
        plan: &plan,
        host: &host,
        clock: &clock,
        source: &reader,
        listener,
    };
    let mut cancel = pin!(pending());
    let mut sink = NoProgress;
    let observation = session
        .observe_target(Reporting {
            cancel: cancel.as_mut(),
            sink: &mut sink,
        })
        .await;
    let Outcome::Completed { verdict, snapshot } = observation.outcome else {
        panic!("selected terminal checks must complete");
    };
    assert_eq!(
        verdict, expected_verdict,
        "optional failure decides only all-observed mode"
    );
    assert_eq!(
        snapshot
            .checks()
            .iter()
            .map(|check| check.name.as_str())
            .collect::<Vec<_>>(),
        expected_names,
        "observer retains selected source evidence"
    );
}
