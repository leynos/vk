//! Session tests for requests the shared budget defers.

use std::future::pending;

use super::{Wiring, plan, run_with};
use crate::watch::auth::AuthError;
use crate::watch::auth::fake::FakeProvider;
use crate::watch::budget::DeferralReason;
use crate::watch::budget::fake::{ClosedBudget, OpenBudget};
use crate::watch::diagnostic::{Diagnostic, DiagnosticClass};
use crate::watch::http::fake::FakeHttp;
use crate::watch::plan::OutputMode;

/// What a session that could not conclude left behind.
struct Deferred {
    /// The diagnostic it ended with.
    diagnostic: Diagnostic,
    /// Everything written to stdout.
    stdout: String,
}

/// Run a 90-second human-framed session whose reads `budget` defers.
async fn run_deferring(http: &FakeHttp, reason: DeferralReason) -> Deferred {
    let provider = FakeProvider::issuing("ghs_a");
    let budget = ClosedBudget(reason);
    let plan = plan(|args| args.timeout = Some("90s".to_owned()));
    let mut stdout = Vec::new();
    let wiring = Wiring {
        provider: &provider,
        budget: &budget,
        mode: OutputMode::Human,
        cancel: pending(),
    };
    let diagnostic = run_with(http, &plan, wiring, &mut stdout)
        .await
        .expect_err("a session that reads nothing has no verdict");
    Deferred {
        diagnostic,
        stdout: String::from_utf8(stdout).expect("output is UTF-8"),
    }
}

#[tokio::test]
async fn deferred_reads_send_nothing_and_end_at_the_deadline() {
    let http = FakeHttp::default();

    let deferred = run_deferring(&http, DeferralReason::Reserve).await;

    assert!(
        http.sent().is_empty(),
        "a deferred read is never sent anyway: {:?}",
        http.sent()
    );
    assert_eq!(
        (deferred.diagnostic.class, deferred.diagnostic.retryable),
        (DiagnosticClass::Timeout, true),
        "the deadline, not the deferral, ends the watch"
    );
    assert_eq!(
        deferred
            .diagnostic
            .last_observation
            .map(|last| last.blocking),
        Some("quota_reserve"),
        "the timeout says what was holding reads back"
    );
    insta::assert_snapshot!("session_human_deferred", deferred.stdout);
}

#[tokio::test]
async fn an_unusable_ledger_is_explained_once() {
    let http = FakeHttp::default();

    let deferred = run_deferring(&http, DeferralReason::LedgerUnavailable).await;

    assert_eq!(
        deferred
            .stdout
            .matches("the quota ledger could not be used")
            .count(),
        1,
        "a reason that does not change is told once: {}",
        deferred.stdout
    );
}

#[tokio::test]
async fn a_deferred_token_request_is_asked_again_until_the_deadline() {
    let http = FakeHttp::default();
    let provider = FakeProvider::failing(AuthError::Deferred(DeferralReason::Cooldown));
    let budget = OpenBudget::default();
    let plan = plan(|args| args.timeout = Some("90s".to_owned()));
    let mut stdout = Vec::new();
    let wiring = Wiring {
        provider: &provider,
        budget: &budget,
        mode: OutputMode::Json,
        cancel: pending(),
    };

    let diagnostic = run_with(&http, &plan, wiring, &mut stdout)
        .await
        .expect_err("no token, no verdict");

    assert_eq!(
        provider.calls.get(),
        2,
        "asked at 0 s and after one polling pause, not in a tight loop"
    );
    assert_eq!(
        (
            diagnostic.class,
            diagnostic.last_observation.map(|last| last.blocking)
        ),
        (DiagnosticClass::Timeout, Some("rate_limit_cooldown")),
        "a deferral at startup is a timeout that names its cause, not an authentication failure"
    );
    assert!(stdout.is_empty(), "no result is written");
}
