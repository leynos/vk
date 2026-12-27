//! Driver tests for revision policy: an expected head, and a followed one.

use std::future::pending;
use std::pin::pin;
use std::time::Duration;

use super::{HEAD, RecordingSink, ScriptedSource, limits, pending_answer, snapshot};
use crate::github_app::clock::Clock as _;
use crate::github_app::clock::fake::FakeClock;
use crate::watch::observe::{Feeds, Limits, NoHints, observe};
use crate::watch::reducer::{HeadPolicy, Outcome, Progress, Stop};
use crate::watch::snapshot::{CheckState, Snapshot};

#[tokio::test]
async fn a_followed_head_is_observed_within_the_original_deadline() {
    let moved = Snapshot {
        head_sha: crate::watch::plan::CommitSha::parse(&"2".repeat(40)).expect("valid test SHA"),
        ..snapshot(&[CheckState::Pending])
    };
    let source = ScriptedSource::new(vec![pending_answer()], Ok(moved));
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();
    let limits = Limits {
        head_policy: HeadPolicy::Follow,
        expected_attempt: None,
        ..limits(Duration::from_secs(600))
    };

    let outcome = observe(
        limits,
        Feeds {
            source: &source,
            hints: &mut NoHints,
            clock: &clock,
        },
        pin!(pending()),
        &mut sink,
    )
    .await
    .outcome;

    assert!(
        matches!(
            &outcome,
            Outcome::Stopped(Stop::Timeout { last: Some(last), .. }) if last.head_sha.as_str() == "2".repeat(40)
        ),
        "the watch times out on the head it followed to: {outcome:?}"
    );
    assert_eq!(
        clock.elapsed(),
        Duration::from_secs(600),
        "a new head does not extend the deadline"
    );
    assert!(
        sink.seen.contains(&Progress::HeadChanged {
            from: HEAD.to_owned(),
            to: "2".repeat(40),
        }),
        "the move is reported: {:?}",
        sink.seen
    );
}

#[tokio::test]
async fn an_expected_head_that_does_not_match_is_superseded() {
    let source = ScriptedSource::new(Vec::new(), Ok(snapshot(&[CheckState::Success])));
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();
    let pinned = "2".repeat(40);
    let limits = Limits {
        head_policy: HeadPolicy::Pin(Some(
            crate::watch::plan::CommitSha::parse(&pinned).expect("valid test SHA"),
        )),
        expected_attempt: None,
        ..limits(Duration::from_secs(3600))
    };

    let outcome = observe(
        limits,
        Feeds {
            source: &source,
            hints: &mut NoHints,
            clock: &clock,
        },
        pin!(pending()),
        &mut sink,
    )
    .await
    .outcome;

    assert_eq!(
        outcome,
        Outcome::Stopped(Stop::Superseded {
            pinned,
            found: HEAD.to_owned()
        }),
        "a passing head that is not the expected one is never a pass"
    );
}
