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
use serde_json::{Value, json};

use super::stub_github::{STUB_INSTALLATION_ID, STUB_TOKEN};
use super::{HEAD, Harness, PR_URL, WatchRun, harness};

/// Where the sandboxed processes keep their state, below the home directory.
const STATE_DIRECTORY: &str = ".local/state/vk";

/// The ledger's key for the GraphQL allowance of the stub's installation.
fn graphql_key(harness: &Harness) -> String {
    format!(
        "{}|6169914|{STUB_INSTALLATION_ID}|graphql",
        harness.github.origin().trim_start_matches("http://")
    )
}

/// Read the ledger the sandboxed processes share.
fn ledger(harness: &Harness) -> String {
    Dir::open_ambient_dir(
        harness.sandbox.home().join(STATE_DIRECTORY),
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

    // How the processes interleave, and so how many reads are sent and
    // whether the points run out before the deadlines do, depends on the
    // host. What must hold under every interleaving is the safety bound:
    // the processes together never spend into the reserve.
    let sent = harness.github.graphql_requests();
    assert!(
        sent <= SPENDABLE,
        "four processes polling together never spend into the reserve: {sent} reads"
    );
    // A watcher stopped by its deadline may have sent a read it never
    // settled, which leaves a lease, or may have sent nothing at all, which
    // leaves no allowance. Where the ledger does hold a count, the count
    // less the leases must not exceed what GitHub has left: the ledger
    // charges every request and also believes the lowest count any reply
    // reported, so it may fall below the truth but never rise above it.
    let text = ledger(&harness);
    let document: Value = serde_json::from_str(&text).expect("the ledger is JSON");
    let allowance = document.pointer(&format!("/allowances/{}", graphql_key(&harness)));
    let believed = allowance
        .and_then(|allowance| allowance.get("remaining"))
        .and_then(Value::as_u64);
    let leased = allowance
        .and_then(|allowance| allowance.get("leases"))
        .and_then(Value::as_array)
        .map_or(0, |leases| leases.len() as u64);
    let truly_left = (1000 + SPENDABLE - sent) as u64;
    assert!(
        believed.is_none_or(|believed| believed.saturating_sub(leased) <= truly_left),
        "the ledger never offers more than the {truly_left} points there are: {text}"
    );
    for run in &runs {
        assert_eq!(run.code, 8, "no watcher can conclude: {run:?}");
    }
}

/// The refusal itself is shown without a race between processes: the
/// ledger is written before the watch starts, saying that only the reserve
/// is left, so the first read the watch attempts is the one refused.
#[rstest]
fn a_watch_that_finds_only_the_reserve_left_sends_nothing(harness: Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    let seeded = json!({
        "version": 1,
        "allowances": { graphql_key(&harness): {
            "limit": 5000,
            "remaining": 1000,
            "reset_at": "2099-01-01T00:00:00Z",
        } },
    });
    let home = Dir::open_ambient_dir(harness.sandbox.home(), ambient_authority())
        .expect("the sandbox has a home directory");
    home.create_dir_all(STATE_DIRECTORY)
        .expect("create the state directory");
    home.write(
        format!("{STATE_DIRECTORY}/watch-ledger.json"),
        seeded.to_string(),
    )
    .expect("seed the ledger");

    let run = harness.watch(&["--json", "--timeout", "5s"]);

    assert_eq!(
        harness.github.graphql_requests(),
        0,
        "a watch that finds only the reserve left sends no read: {run:?}"
    );
    assert_eq!(
        (run.code, blocking(&run).as_deref()),
        (8, Some("quota_reserve")),
        "the reserve is what held the watch back: {run:?}"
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
