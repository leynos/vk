//! Process tests for the request allowance watches share.
//!
//! Invocations in one sandbox share a ledger, as separate processes on one
//! host do. These tests look at what the ledger holds and at what the
//! processes send; the scenarios in `tests/features/watch_quota.feature`
//! cover what a user sees.

use std::io::{BufRead, BufReader, Lines};
use std::process::{Child, ChildStdout, Stdio};
use std::thread;
use std::time::Duration;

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

/// Write a ledger that says `remaining` GraphQL points are left, before any
/// watch starts.
fn seed_ledger(harness: &Harness, remaining: u32) {
    let seeded = json!({
        "version": 1,
        "allowances": { graphql_key(harness): {
            "limit": 5000,
            "remaining": remaining,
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

/// A watch that streams its records, running until it is stopped.
struct Streaming {
    /// The process.
    child: Child,
    /// Its records, one to a line.
    records: Lines<BufReader<ChildStdout>>,
}

impl Streaming {
    /// Start a watch of the pull request that reports as it goes. Its
    /// deadline is far away: the test stops it once it has seen enough.
    fn start(harness: &Harness) -> Self {
        let mut child = harness
            .sandbox
            .command(&["watch", PR_URL, "--json", "--stream", "--timeout", "1m"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start a watcher");
        let stdout = child.stdout.take().expect("the watcher's output is piped");
        Self {
            child,
            records: BufReader::new(stdout).lines(),
        }
    }

    /// Read records until the watch says the reserve refused it a read.
    ///
    /// Waiting on the record, not on a clock, is what makes the tests below
    /// independent of how fast the host starts a process.
    fn until_refused(&mut self) {
        let is_refusal = |line: &String| {
            let record: Value = serde_json::from_str(line).expect("a record is JSON");
            (record.get("event"), record.get("reason"))
                == (Some(&json!("deferred")), Some(&json!("quota_reserve")))
        };
        let refused = self
            .records
            .by_ref()
            .map(|line| line.expect("read a record"))
            .any(|line| is_refusal(&line));
        assert!(refused, "the watch ended without being refused a read");
    }
}

impl Drop for Streaming {
    fn drop(&mut self) {
        // The watch would otherwise run to its distant deadline. Nothing
        // can be done here about a process that is already gone.
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

#[rstest]
fn concurrent_watches_together_spend_only_what_is_above_the_reserve(harness: Harness) {
    /// Points above the default reserve of 1000.
    const SPENDABLE: usize = 5;
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    harness.github.grant_graphql(1005);

    // Four processes poll together until each has been refused, so every
    // one of them has contended for the points above the reserve. A refusal
    // needs a count, and a count comes only from a reply, so at least one
    // read was sent. The ledger may refuse a point early, because replies
    // settled out of order make it count low; it must never refuse late.
    let mut watchers: Vec<Streaming> = (0..4).map(|_| Streaming::start(&harness)).collect();
    for watcher in &mut watchers {
        watcher.until_refused();
    }
    drop(watchers);

    let sent = harness.github.graphql_requests();
    assert!(
        (1..=SPENDABLE).contains(&sent),
        "together the processes spend only what is above the reserve: {sent} reads"
    );
    // The ledger charges every request and also believes the lowest count
    // any reply reported, so it may fall below what GitHub has left, which
    // errs towards the reserve. It must never rise above it.
    let text = ledger(&harness);
    let document: Value = serde_json::from_str(&text).expect("the ledger is JSON");
    let believed = document
        .pointer(&format!("/allowances/{}/remaining", graphql_key(&harness)))
        .and_then(Value::as_u64);
    assert!(
        believed.is_some_and(|believed| believed <= 1000),
        "the ledger never offers more than the reserve that is left: {text}"
    );
}

/// The ledger is written before the watch starts, saying that only the
/// reserve is left, so the first read the watch attempts is the one refused.
#[rstest]
fn a_watch_that_finds_only_the_reserve_left_sends_nothing(harness: Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    seed_ledger(&harness, 1000);

    let mut watcher = Streaming::start(&harness);
    watcher.until_refused();
    drop(watcher);

    assert_eq!(
        harness.github.graphql_requests(),
        0,
        "a watch that finds only the reserve left sends no read"
    );
}

/// The interleaving is arranged, not hoped for: the stub leaves the first
/// watch's read unanswered, so the one spendable point is promised to a read
/// in flight for as long as the second watch needs to ask for it.
#[rstest]
fn a_point_promised_to_a_read_in_flight_is_not_spent_twice(harness: Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    seed_ledger(&harness, 1001);
    harness.github.hold_graphql();

    let first = Streaming::start(&harness);
    // Wait on the stub, which says when the read has arrived; the bound
    // only ends a run in which the first watch never sends one.
    let is_out = (0..12_000).any(|_| {
        let is_out = harness.github.graphql_in_flight() > 0;
        if !is_out {
            thread::sleep(Duration::from_millis(5));
        }
        is_out
    });
    assert!(is_out, "the first watch never sent its read");
    let mut second = Streaming::start(&harness);
    second.until_refused();

    assert_eq!(
        (
            harness.github.graphql_in_flight(),
            harness.github.graphql_requests()
        ),
        (1, 0),
        "the second process asks for nothing while the first one's read is out"
    );
    // The stub goes on holding a request whose client has given up, so the
    // ledger is asked too: the first reservation must still stand at the
    // moment the second process has been refused.
    let text = ledger(&harness);
    let document: Value = serde_json::from_str(&text).expect("the ledger is JSON");
    let leases = document
        .pointer(&format!("/allowances/{}/leases", graphql_key(&harness)))
        .and_then(Value::as_array)
        .map(Vec::len);
    assert_eq!(
        leases,
        Some(1),
        "the point was refused because it is promised, not because it was spent: {text}"
    );
    drop((first, second));
}

#[rstest]
fn a_pause_is_recorded_once_and_no_process_retries_into_it(harness: Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    harness.github.limit_next_graphql(60);

    let before = chrono::Utc::now();
    let first = harness.watch(&["--json", "--timeout", "3s"]);
    let second = harness.watch(&["--json", "--timeout", "3s"]);

    let after = chrono::Utc::now();
    let bounds = (before + chrono::Duration::seconds(60))..=(after + chrono::Duration::seconds(60));
    for watch in [&first, &second] {
        let retry = watch.stderr_document();
        let when = retry
            .get("retry_after")
            .and_then(Value::as_str)
            .expect("the first rate-limited read and later deferrals name the retry time");
        let deadline = chrono::DateTime::parse_from_rfc3339(when)
            .expect("retry_after is an absolute timestamp")
            .with_timezone(&chrono::Utc);
        assert!(
            bounds.contains(&deadline),
            "retry_after must follow the configured 60-second pause: {when}"
        );
    }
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
