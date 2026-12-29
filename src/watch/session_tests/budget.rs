//! Session tests for requests the shared budget defers.

use std::future::{Future, pending};
use std::pin::pin;
use std::time::Duration;

use futures::future::lazy;
use rstest::rstest;

use super::{Session, Wiring, host, plan, run_with};
use crate::watch::api::RequestCounts;
use crate::watch::auth::fake::{FakeProvider, credential};
use crate::watch::auth::{
    AuthError, InstallationCredential, PULL_REQUEST_PERMISSIONS, TokenProvider, TokenScope,
};
use crate::watch::budget::DeferralReason;
use crate::watch::budget::fake::{ClosedBudget, FakeCapability, OpenBudget};
use crate::watch::clock::Clock;
use crate::watch::clock::fake::FakeClock;
use crate::watch::diagnostic::{Diagnostic, DiagnosticClass};
use crate::watch::http::fake::FakeHttp;
use crate::watch::output::human::Style;
use crate::watch::plan::{OutputMode, WatchPlan};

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
    let provider = FakeProvider::failing(AuthError::Deferred(crate::watch::budget::Deferral {
        reason: DeferralReason::Cooldown,
        until: None,
    }));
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

#[tokio::test]
async fn fallback_authentication_cooldown_reaches_the_timeout_diagnostic() {
    let http = FakeHttp::default();
    let until = FakeClock::new().now() + chrono::Duration::seconds(60);
    let provider = FakeProvider::failing(AuthError::Deferred(crate::watch::budget::Deferral {
        reason: DeferralReason::Cooldown,
        until: Some(until),
    }));
    let budget = OpenBudget::default();
    let plan = plan(|args| args.timeout = Some("30s".to_owned()));
    let mut stdout = Vec::new();
    let wiring = Wiring {
        provider: &provider,
        budget: &budget,
        mode: OutputMode::Json,
        cancel: pending(),
    };

    let diagnostic = run_with(&http, &plan, wiring, &mut stdout)
        .await
        .expect_err("fallback cooldown outlasts the watch deadline");
    assert_eq!(
        diagnostic.class,
        DiagnosticClass::Timeout,
        "watch times out"
    );
    assert_eq!(
        diagnostic.retry_after.as_deref(),
        Some("1970-01-01T00:01:00Z"),
        "startup keeps the fallback deadline for the caller"
    );
    assert!(stdout.is_empty(), "failed JSON watch writes no result");
}

#[tokio::test]
async fn a_deferred_token_request_is_explained_once_while_it_lasts() {
    let http = FakeHttp::default();
    let provider = FakeProvider::failing(AuthError::Deferred(crate::watch::budget::Deferral {
        reason: DeferralReason::Cooldown,
        until: None,
    }));
    let budget = OpenBudget::default();
    let plan = plan(|args| args.timeout = Some("5m".to_owned()));
    let mut stdout = Vec::new();
    let wiring = Wiring {
        provider: &provider,
        budget: &budget,
        mode: OutputMode::Human,
        cancel: pending(),
    };

    run_with(&http, &plan, wiring, &mut stdout)
        .await
        .expect_err("no token, no verdict");

    let transcript = String::from_utf8(stdout).expect("output is UTF-8");
    assert!(
        provider.calls.get() > 2,
        "the request was deferred repeatedly"
    );
    assert_eq!(
        transcript.matches("Waiting: ").count(),
        1,
        "a pause before the first token is told once, not hidden: {transcript}"
    );
}

/// Refuses every token, but only after the watch's deadline has passed.
struct LateRefusal<'a>(&'a FakeClock);

impl TokenProvider for LateRefusal<'_> {
    fn installation_token(
        &self,
        _scope: TokenScope<'_>,
    ) -> impl Future<Output = Result<InstallationCredential, AuthError>> {
        lazy(|_| {
            self.0.advance(Duration::from_secs(120));
            Err(AuthError::AppRejected)
        })
    }
}

/// Run a machine-framed session that asks `provider` for its tokens, and
/// return the diagnostic it ends with.
async fn refused<P: TokenProvider>(
    provider: &P,
    clock: &FakeClock,
    plan: &WatchPlan,
) -> Diagnostic {
    let (host, counts) = (host(), RequestCounts::default());
    let (budget, capability) = (OpenBudget::default(), FakeCapability::default());
    let session = Session {
        plan,
        host: &host,
        http: &FakeHttp::default(),
        clock,
        provider,
        counts: &counts,
        budget: &budget,
        capability: &capability,
        mode: OutputMode::Json,
        style: Style::PLAIN,
    };
    session
        .run(pin!(pending()), &mut Vec::new())
        .await
        .expect_err("no token, no verdict")
}

#[tokio::test]
async fn an_answer_that_arrives_after_the_deadline_is_a_timeout() {
    let clock = FakeClock::new();
    let plan = plan(|args| args.timeout = Some("90s".to_owned()));

    let diagnostic = refused(&LateRefusal(&clock), &clock, &plan).await;

    assert_eq!(
        diagnostic.class,
        DiagnosticClass::Timeout,
        "the deadline had passed before the refusal arrived: {diagnostic:?}"
    );
}

/// An installation without the permission that reads branch protection,
/// and perhaps without those the pull request itself needs.
struct Ungranted {
    /// Whether the pull request's own permissions are granted.
    has_target_access: bool,
}

impl TokenProvider for Ungranted {
    fn installation_token(
        &self,
        scope: TokenScope<'_>,
    ) -> impl Future<Output = Result<InstallationCredential, AuthError>> {
        let permissions = scope.permissions;
        let is_granted = self.has_target_access && permissions == PULL_REQUEST_PERMISSIONS;
        lazy(move |_| {
            if is_granted {
                Ok(credential("ghs_a", 3600))
            } else {
                Err(AuthError::PermissionsUnavailable { permissions })
            }
        })
    }
}

#[rstest]
#[case::only_the_policy_is_unreadable(true, 5, "requirements_unavailable")]
#[case::the_target_is_unreadable_too(false, 3, "permissions_unavailable")]
#[tokio::test]
async fn refused_permissions_are_a_policy_loss_only_when_the_target_can_be_read(
    #[case] has_target_access: bool,
    #[case] exit_code: u8,
    #[case] code: &str,
) {
    let plan = plan(|args| args.required = true);

    let diagnostic = refused(&Ungranted { has_target_access }, &FakeClock::new(), &plan).await;

    assert_eq!(
        (diagnostic.class.exit_code(), diagnostic.code),
        (exit_code, code),
        "unexpected diagnostic: {}",
        diagnostic.message
    );
}
