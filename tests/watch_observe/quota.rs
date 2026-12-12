//! Process tests for the request allowance watches share.
//!
//! Invocations in one sandbox share a ledger, as separate processes on one
//! host do. These tests look at what the ledger holds and at what the
//! processes send; the scenarios in `tests/features/watch_quota.feature`
//! cover what a user sees.

use std::process::Stdio;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use rstest::rstest;
use serde_json::Value;

use super::stub_github::{STUB_INSTALLATION_ID, STUB_TOKEN};
use super::{HEAD, Harness, PR_URL, WatchRun, harness};

/// Read the ledger the sandboxed processes share.
fn ledger(harness: &Harness) -> String {
    Dir::open_ambient_dir(
        harness.sandbox.home().join(".local/state/vk"),
        ambient_authority(),
    )
    .expect("the watch created its state directory")
    .read_to_string("watch-ledger.json")
    .expect("the watch wrote a ledger")
}

/// What a timed-out run says was holding it back.
fn blocking(run: &WatchRun) -> Option<String> {
    run.stderr_document()
        .pointer("/last_observation/blocking")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[rstest]
fn the_ledger_records_what_github_reported_and_no_secret(harness: Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);
    harness.github.grant_graphql(4990);

    let run = harness.watch(&["--json", "--timeout", "30s"]);

    assert_eq!(run.code, 0, "an ample allowance does not hinder: {run:?}");
    let text = ledger(&harness);
    let document: Value = serde_json::from_str(&text).expect("the ledger is JSON");
    let key = format!(
        "{}|6169914|{STUB_INSTALLATION_ID}|graphql",
        harness.github.origin().trim_start_matches("http://")
    );
    assert_eq!(
        document.pointer(&format!("/allowances/{key}/remaining")),
        Some(&Value::from(4988)),
        "the read and its verification each spent a point: {text}"
    );
    assert_eq!(
        document
            .pointer(&format!("/allowances/{key}/leases"))
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0),
        "a finished watch leaves nothing reserved: {text}"
    );
    assert!(
        !text.contains(STUB_TOKEN) && !text.contains("leynos") && !text.contains("example"),
        "the ledger names no credential and no repository: {text}"
    );
}

#[rstest]
fn concurrent_watches_together_spend_only_what_is_above_the_reserve(harness: Harness) {
    /// Points above the default reserve of 1000.
    const SPENDABLE: usize = 5;
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    harness.github.grant_graphql(1005);

    let watchers: Vec<_> = (0..4)
        .map(|_| {
            harness
                .sandbox
                .command(&["watch", PR_URL, "--json", "--timeout", "2s"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("start a watcher")
        })
        .collect();
    let runs: Vec<WatchRun> = watchers
        .into_iter()
        .map(|watcher| WatchRun::from_output(watcher.wait_with_output().expect("watcher exits")))
        .collect();

    // How many reads were sent depends on the host: a watcher that reserves
    // a point as its deadline arrives may never send the read. What must
    // hold however the processes interleave is that no more than the
    // spendable points were sent, and that nothing spendable was left idle.
    let sent = harness.github.graphql_requests();
    assert!(
        (1..=SPENDABLE).contains(&sent),
        "four processes polling together never spend into the reserve: {sent} reads"
    );
    let text = ledger(&harness);
    let document: Value = serde_json::from_str(&text).expect("the ledger is JSON");
    let key = format!(
        "{}|6169914|{STUB_INSTALLATION_ID}|graphql",
        harness.github.origin().trim_start_matches("http://")
    );
    let remaining = document
        .pointer(&format!("/allowances/{key}/remaining"))
        .and_then(Value::as_u64);
    let reserved = document
        .pointer(&format!("/allowances/{key}/leases"))
        .and_then(Value::as_array)
        .map(|leases| leases.len() as u64);
    assert_eq!(
        remaining.zip(reserved).map(|(left, held)| left - held),
        Some(1000),
        "what is left, less what is reserved in flight, is exactly the reserve: {text}"
    );
    for run in &runs {
        assert_eq!(run.code, 8, "no watcher can conclude: {run:?}");
    }
    assert!(
        runs.iter()
            .any(|run| blocking(run).as_deref() == Some("quota_reserve")),
        "the reserve, not the deadline alone, is what held the watchers back: {runs:?}"
    );
}

#[rstest]
fn a_pause_is_recorded_once_and_no_process_retries_into_it(harness: Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    harness.github.limit_next_graphql(60);

    let first = harness.watch(&["--json", "--timeout", "3s"]);
    let second = harness.watch(&["--json", "--timeout", "3s"]);

    assert_eq!(
        (first.code, second.code),
        (8, 8),
        "neither watch can conclude: {first:?} {second:?}"
    );
    assert_eq!(
        (blocking(&first), blocking(&second)),
        (
            Some("rate_limit_cooldown".to_owned()),
            Some("rate_limit_cooldown".to_owned())
        ),
        "both watches name the pause"
    );
    assert_eq!(
        harness.github.graphql_requests(),
        1,
        "the refused request is the only one sent in the pause: {:?}",
        harness.github.requests()
    );
}
