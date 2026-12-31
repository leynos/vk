//! Translate observation stops into diagnostics.
//!
//! Only a verified verdict becomes a result document. Every other way an
//! observation ends is an operational failure with its own exit class, so a
//! caller can never mistake "stopped looking" for "CI passed".

use chrono::SecondsFormat;

use super::diagnostic::{Diagnostic, DiagnosticClass, LastObservation};
use super::reducer::{Blocking, PolicyLoss, Stop};
use super::sanitize::for_display;
use super::snapshot::{Counts, Snapshot};

/// Build the diagnostic for an observation that ended without a verdict.
pub(crate) fn stop_diagnostic(stop: Stop) -> Diagnostic {
    match stop {
        Stop::Superseded { pinned, found } => superseded(
            "head_superseded",
            format!(
                "the pull request head is {}, not the pinned revision {}",
                for_display(&found),
                for_display(&pinned)
            ),
        ),
        Stop::AttemptSuperseded { pinned, found } => superseded(
            "attempt_superseded",
            format!("the workflow run is on attempt {found}, not the pinned attempt {pinned}"),
        ),
        Stop::TargetClosed(state) => unavailable(
            "target_closed",
            format!(
                "the pull request is {} and its checks did not complete",
                state.as_str()
            ),
        ),
        Stop::Unclassifiable => unavailable(
            "unclassifiable_check",
            "a completed check has a conclusion this version of vk cannot classify",
        ),
        Stop::EvidenceIncomplete(reason) => unavailable(
            "evidence_incomplete",
            format!(
                "the checks could not be read completely ({})",
                reason.as_str()
            ),
        ),
        Stop::AccessDenied => access_denied(),
        Stop::Signing => signing_failed(),
        Stop::InvalidRequest => {
            unavailable("unexpected_response", "vk could not build the request")
        }
        Stop::Protocol => unavailable(
            "unexpected_response",
            "GitHub returned a response vk could not interpret",
        ),
        Stop::StreamUnavailable(loss) => unavailable(
            "transport_unavailable",
            format!(
                "--transport sse needs an event stream, but {} ({})",
                loss.describe(),
                loss.as_str()
            ),
        ),
        Stop::RequirementsUnavailable(loss) => requirements_unavailable(loss),
        Stop::NoRequiredChecks => unavailable(
            "no_required_checks",
            concat!(
                "the base branch requires no checks, so --required has nothing to decide; ",
                "omit --required to observe all checks",
            ),
        ),
        Stop::Timeout { last, blocking } => timeout_diagnostic(last.as_deref(), blocking),
        Stop::Interrupted => Diagnostic::new(
            DiagnosticClass::Interrupted,
            "interrupted",
            "observation was cancelled before a verdict",
        ),
    }
}

/// A stop because the revision under observation was replaced.
fn superseded(code: &'static str, message: String) -> Diagnostic {
    Diagnostic::new(DiagnosticClass::Superseded, code, message)
}

/// The installation cannot read the target or its checks.
fn access_denied() -> Diagnostic {
    Diagnostic::new(
        DiagnosticClass::Authentication,
        "access_denied",
        "the App installation cannot read the target or its checks",
    )
}

/// The App private key could not be read or used to sign.
fn signing_failed() -> Diagnostic {
    Diagnostic::new(
        DiagnosticClass::Authentication,
        "signing_failed",
        "the App private key could not be read or used to sign",
    )
}

/// A stop because GitHub's answers could not establish a verdict.
fn unavailable(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(DiagnosticClass::ObservationUnavailable, code, message)
}

/// Build the diagnostic for required checks that cannot be established.
///
/// Observing all checks instead would answer a question the caller did not
/// ask, so the watch ends without a verdict.
pub(crate) fn requirements_unavailable(loss: PolicyLoss) -> Diagnostic {
    unavailable(
        "requirements_unavailable",
        format!(
            "the required checks cannot be established: {} ({})",
            loss.describe(),
            loss.as_str()
        ),
    )
}

/// Build the timeout diagnostic with the last state and blocking reason.
fn timeout_diagnostic(last: Option<&Snapshot>, blocking: Blocking) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(
        DiagnosticClass::Timeout,
        "timeout",
        format!(
            "the deadline expired before a verdict (blocked on: {})",
            blocking.as_str()
        ),
    );
    diagnostic.retryable = true;
    if let Blocking::Deferred(deferral) = blocking {
        diagnostic.retry_after = deferral.until.map(|until| {
            until
                .to_rfc3339_opts(SecondsFormat::AutoSi, true)
                .into_boxed_str()
        });
    }
    diagnostic.last_observation = Some(Box::new(LastObservation {
        blocking: blocking.as_str(),
        head_sha: last.map(|snapshot| snapshot.head_sha.clone()),
        observed_at: last.map(|snapshot| {
            snapshot
                .observed_at
                .to_rfc3339_opts(SecondsFormat::Secs, true)
        }),
        counts: last.map(|snapshot| Counts::of(snapshot.reported())),
    }));
    diagnostic
}

#[cfg(test)]
mod tests {
    //! Tests for the mapping from stops to exit classes.

    use chrono::{DateTime, Utc};
    use rstest::rstest;

    use super::stop_diagnostic;
    use crate::watch::reducer::{Blocking, PolicyLoss, Stop};
    use crate::watch::snapshot::{
        Base, CheckKind, CheckRecord, CheckState, Completeness, IncompleteReason, PrState, Snapshot,
    };

    /// A snapshot with one pending check.
    fn pending_snapshot() -> Snapshot {
        Snapshot {
            requirements: None,
            head_sha: "1".repeat(40),
            pr_state: PrState::Open,
            base: Base::default(),
            attempt: None,
            jobs: Vec::new(),
            checks: vec![CheckRecord {
                name: "build".to_owned(),
                kind: CheckKind::CheckRun,
                state: CheckState::Pending,
                url: None,
                app: None,
                app_id: None,
                is_required: None,
            }],
            completeness: Completeness::Complete,
            observed_at: DateTime::<Utc>::UNIX_EPOCH,
        }
    }

    #[rstest]
    #[case::superseded(
        Stop::Superseded { pinned: "1".repeat(40), found: "2".repeat(40) },
        4,
        "head_superseded"
    )]
    #[case::rerun(Stop::AttemptSuperseded { pinned: 1, found: 2 }, 4, "attempt_superseded")]
    #[case::closed(Stop::TargetClosed(PrState::Closed), 5, "target_closed")]
    #[case::merged(Stop::TargetClosed(PrState::Merged), 5, "target_closed")]
    #[case::unclassifiable(Stop::Unclassifiable, 5, "unclassifiable_check")]
    #[case::incomplete(
        Stop::EvidenceIncomplete(IncompleteReason::CollectionLimit),
        5,
        "evidence_incomplete"
    )]
    #[case::access(Stop::AccessDenied, 3, "access_denied")]
    #[case::signing(Stop::Signing, 3, "signing_failed")]
    #[case::protocol(Stop::Protocol, 5, "unexpected_response")]
    #[case::local(Stop::InvalidRequest, 5, "unexpected_response")]
    #[case::policy(
        Stop::RequirementsUnavailable(PolicyLoss::ProtectionInaccessible),
        5,
        "requirements_unavailable"
    )]
    #[case::no_policy(Stop::NoRequiredChecks, 5, "no_required_checks")]
    #[case::timeout(Stop::Timeout { last: None, blocking: Blocking::Starting }, 8, "timeout")]
    #[case::interrupted(Stop::Interrupted, 130, "interrupted")]
    fn stops_map_to_documented_exit_codes(
        #[case] stop: Stop,
        #[case] exit_code: u8,
        #[case] code: &str,
    ) {
        let diagnostic = stop_diagnostic(stop);
        assert_eq!(
            diagnostic.class.exit_code(),
            exit_code,
            "unexpected exit code for {code}"
        );
        assert_eq!(diagnostic.code, code, "unexpected diagnostic code");
        assert_ne!(
            diagnostic.class.exit_code(),
            0,
            "no stop may look like a satisfied verdict"
        );
    }

    #[test]
    fn a_run_timeout_counts_the_jobs_last_seen() {
        let job = |name: &str, state: CheckState| CheckRecord {
            name: name.to_owned(),
            kind: CheckKind::Job,
            state,
            url: None,
            app: None,
            app_id: None,
            is_required: None,
        };
        let last = Snapshot {
            attempt: Some(1),
            jobs: vec![
                job("build", CheckState::Success),
                job("test", CheckState::Pending),
            ],
            ..pending_snapshot()
        };
        let diagnostic = stop_diagnostic(Stop::Timeout {
            last: Some(Box::new(last)),
            blocking: Blocking::ChecksPending,
        });
        let counts = diagnostic
            .last_observation
            .and_then(|observation| observation.counts)
            .map(|counts| (counts.satisfied, counts.pending));
        assert_eq!(
            counts,
            Some((1, 1)),
            "the tally describes the run's jobs, as the progress lines did"
        );
    }

    #[test]
    fn a_timeout_carries_the_last_observation() {
        let stop = Stop::Timeout {
            last: Some(Box::new(pending_snapshot())),
            blocking: Blocking::ChecksPending,
        };
        let diagnostic = stop_diagnostic(stop);
        insta::assert_snapshot!(
            serde_json::to_string_pretty(&diagnostic.document()).expect("document renders"),
            @r#"
        {
          "schema_version": "1",
          "kind": "vk.watch.diagnostic",
          "class": "timeout",
          "code": "timeout",
          "exit_code": 8,
          "retryable": true,
          "message": "the deadline expired before a verdict (blocked on: checks_pending)",
          "last_observation": {
            "blocking": "checks_pending",
            "head_sha": "1111111111111111111111111111111111111111",
            "observed_at": "1970-01-01T00:00:00Z",
            "counts": {
              "satisfied": 0,
              "failed": 0,
              "pending": 1,
              "unknown": 0
            }
          }
        }
        "#
        );
    }
}
