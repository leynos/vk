//! Tests for keeping an event stream attached.
//!
//! Each test scripts GitHub's replies and collects the signals the
//! listener sends. The fake clock advances only when the listener sleeps,
//! so elapsed time is exactly the pauses it took. The listener runs ahead
//! of the collector, so the pause that follows the last collected signal
//! has been taken by the time a test looks.

use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;

use super::Listener;

#[path = "listener_tests/date.rs"]
mod date;
#[path = "listener_tests/endings.rs"]
mod endings;
use crate::watch::api::{ApiClient, ApiOrigin, RequestCounts};
use crate::watch::auth::fake::{FakeProvider, credential};
use crate::watch::auth::{PULL_REQUEST_PERMISSIONS, TokenScope};
use crate::watch::budget::Budget;
use crate::watch::budget::fake::{FakeCapability, OpenBudget};
use crate::watch::clock::Clock as _;
use crate::watch::clock::fake::FakeClock;
use crate::watch::http::fake::{FakeBody, FakeHttp};
use crate::watch::reducer::{StreamLoss, StreamSignal};
use crate::watch::snapshot::Tokens;
use crate::watch::stream::beside;

/// Installation the fake credential belongs to.
const INSTALLATION: u64 = 42;
/// A heartbeat, as the server sends it.
const HEARTBEAT: &str = ": heartbeat\n\n";
/// An event worth reading the pull request for.
const EVENT: &str = "event: com.github.pull_request.head.changed.v1\ndata: {}\n\n";
/// The server asking the client to attach again.
const RECONNECT: &str = "event: github.stream.end\ndata: {\"outcome\":\"reconnect\"}\n\n";
/// The server saying the subscription reached the end of its life.
const EXPIRED: &str = concat!(
    "event: github.stream.end\n",
    "data: {\"outcome\":\"subscription_ended\",\"reason\":\"expired\"}\n\n"
);

/// What a listener did before the test stopped listening.
struct Heard {
    /// Signals sent, in order.
    signals: Vec<StreamSignal>,
    /// Time the listener spent pausing or waiting on a silent stream.
    elapsed: Duration,
    /// Installations recorded as lacking the preview.
    noted: Vec<u64>,
}

/// What surrounds the listener in one test.
struct Setting<'a> {
    /// Shared request budget; one that admits everything when `None`.
    budget: Option<&'a dyn Budget>,
    /// What the host already knows about the preview.
    capability: FakeCapability,
    /// Source of replacement tokens.
    provider: FakeProvider,
    /// Seconds until the first token expires.
    token_seconds: i64,
    /// Fake time when the listener starts, measured from the Unix epoch.
    initial_elapsed: Duration,
}

impl Default for Setting<'static> {
    fn default() -> Self {
        Self {
            budget: None,
            capability: FakeCapability::default(),
            provider: FakeProvider::issuing("ghs_renewed"),
            token_seconds: 3600,
            initial_elapsed: Duration::ZERO,
        }
    }
}

/// A listener under test, with the fakes it shares with its surroundings.
struct Rig<'a> {
    /// The listener.
    listener: Listener<'a, FakeHttp, FakeClock, FakeProvider>,
    /// The token holder it shares with whoever reads snapshots.
    tokens: &'a Tokens<'a, FakeClock, FakeProvider>,
    /// The clock both run by.
    clock: &'a FakeClock,
}

/// Build a listener against `http` and hand it to `exercise`.
async fn with_listener<T>(
    http: &FakeHttp,
    setting: &Setting<'_>,
    exercise: impl AsyncFnOnce(Rig<'_>) -> T,
) -> T {
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let clock = FakeClock::new();
    clock.advance(setting.initial_elapsed);
    let open = OpenBudget::default();
    let scope = TokenScope {
        owner: "octo",
        repo: "widgets",
        permissions: PULL_REQUEST_PERMISSIONS,
    };
    let held = credential("ghs_token", setting.token_seconds);
    let tokens = Tokens::new(&clock, &setting.provider, scope, held);
    let listener = Listener {
        api: ApiClient::new(http, &origin, &counts, setting.budget.unwrap_or(&open)),
        tokens: &tokens,
        clock: &clock,
        capability: &setting.capability,
        installation_id: INSTALLATION,
        resource_url: "https://github.com/octo/widgets/pull/7".to_owned(),
    };
    exercise(Rig {
        listener,
        tokens: &tokens,
        clock: &clock,
    })
    .await
}

/// Run a listener against `http` until it has sent `limit` signals or
/// given up, whichever comes first.
async fn listen(http: &FakeHttp, setting: Setting<'_>, limit: usize) -> Heard {
    let (signals, elapsed) = with_listener(http, &setting, async |rig| {
        let (sender, mut receiver) = mpsc::channel(1);
        let collecting = async {
            let mut signals = Vec::new();
            while signals.len() < limit {
                match receiver.recv().await {
                    Some(signal) => signals.push(signal),
                    None => break,
                }
            }
            signals
        };
        let signals = beside(collecting, rig.listener.run(sender)).await;
        (signals, rig.clock.elapsed())
    })
    .await;
    Heard {
        signals,
        elapsed,
        noted: setting.capability.disabled.borrow().clone(),
    }
}

/// Listen with nothing unusual around the listener.
async fn heard(http: &FakeHttp, limit: usize) -> Vec<StreamSignal> {
    listen(http, Setting::default(), limit).await.signals
}

/// Queue a successful subscription.
fn subscribe_ok(http: &FakeHttp) {
    http.reply(201, &json!({ "id": "sub_1" }));
}

/// The method and path of each request sent, in order.
fn requests(http: &FakeHttp) -> Vec<String> {
    http.sent()
        .iter()
        .map(|sent| {
            let path = sent.url.trim_start_matches("https://api.github.com");
            format!("{} {path}", sent.method)
        })
        .collect()
}

/// A lost connection that the listener will try to restore.
const LOST: StreamSignal = StreamSignal::Detached(StreamLoss::Disconnected);

#[tokio::test]
async fn it_subscribes_attaches_and_passes_on_events_but_not_heartbeats() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    http.stream(FakeBody::ending(&[HEARTBEAT, EVENT, HEARTBEAT, EVENT]));

    let signals = heard(&http, 4).await;

    assert_eq!(
        signals,
        [
            StreamSignal::Attached,
            StreamSignal::Hint,
            StreamSignal::Hint,
            LOST
        ],
        "attachment, one hint for each event, and the loss when the server hangs up"
    );
    assert_eq!(
        requests(&http),
        [
            "POST /event-subscriptions",
            "GET /event-subscriptions/sub_1/events"
        ],
        "one subscription, then its stream"
    );
    let sent = http.sent();
    assert!(
        sent.iter()
            .all(|request| request.authorization == "Bearer ghs_token"),
        "both requests carry the installation token: {sent:?}"
    );
}

#[tokio::test]
async fn an_event_split_across_chunks_is_one_hint() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    let (first, second) = EVENT.split_at(9);
    http.stream(FakeBody::ending(&[first, second]));

    let signals = heard(&http, 3).await;

    assert_eq!(
        signals,
        [StreamSignal::Attached, StreamSignal::Hint, LOST],
        "the network decides where chunks end, not where events do"
    );
}

#[tokio::test]
async fn a_lost_stream_is_reattached_without_subscribing_again() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    http.stream(FakeBody::ending(&[HEARTBEAT, RECONNECT]));
    http.stream(FakeBody::ending(&[EVENT]));

    let signals = heard(&http, 4).await;

    assert_eq!(
        signals,
        [
            StreamSignal::Attached,
            LOST,
            StreamSignal::Attached,
            StreamSignal::Hint
        ],
        "a reconnect request is a loss followed by a new attachment"
    );
    assert_eq!(
        requests(&http),
        [
            "POST /event-subscriptions",
            "GET /event-subscriptions/sub_1/events",
            "GET /event-subscriptions/sub_1/events"
        ],
        "the subscription outlives a connection"
    );
}

#[tokio::test]
async fn a_silent_stream_is_given_up_after_the_idle_timeout() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    http.stream(FakeBody::silent(&[HEARTBEAT]));

    let result = listen(&http, Setting::default(), 2).await;

    assert_eq!(
        result.signals,
        [StreamSignal::Attached, LOST],
        "a connection that stops talking is not trusted to still be one"
    );
    assert_eq!(
        result.elapsed,
        Duration::from_millis(45_500),
        "the stream is given the idle timeout, then the first pause begins"
    );
}

#[tokio::test]
async fn pauses_double_while_nothing_works_and_start_over_once_something_does() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    // Three attempts fail outright; the fourth delivers a heartbeat and
    // ends; the fifth fails again.
    for _ in 0..3 {
        http.refuse_stream(502, &json!({}));
    }
    http.stream(FakeBody::ending(&[HEARTBEAT]));
    http.refuse_stream(502, &json!({}));
    http.refuse_stream(502, &json!({}));

    let result = listen(&http, Setting::default(), 7).await;

    assert_eq!(
        result.signals,
        [LOST, LOST, LOST, StreamSignal::Attached, LOST, LOST, LOST],
        "every failed attempt is reported; the reducer decides what is news"
    );
    // The fake clock's jitter is the low end, half the nominal pause:
    // 0.5 s, 1 s and 2 s before the working stream, then the same again:
    // seven seconds in all.
    assert_eq!(
        result.elapsed,
        Duration::from_secs(7),
        "the pause doubles after each failure and resets after a live stream"
    );
}

#[tokio::test]
async fn a_stream_that_opens_only_to_close_does_not_reset_the_pause() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    for _ in 0..3 {
        http.stream(FakeBody::ending(&[RECONNECT]));
    }

    let result = listen(&http, Setting::default(), 6).await;

    assert_eq!(
        result.elapsed,
        Duration::from_millis(500 + 1000 + 2000),
        "a server that hangs up at once is not hammered: {:?}",
        result.signals
    );
}

#[tokio::test]
async fn the_pause_never_exceeds_a_minute_unless_github_asks() {
    let http = FakeHttp::default();
    subscribe_ok(&http);

    // With nothing scripted every attempt fails in transport.
    let result = listen(&http, Setting::default(), 12).await;

    // Half of 1, 2, 4, 8, 16, 32 s, then half of the 60 s ceiling.
    let expected = Duration::from_millis(500 + 1000 + 2000 + 4000 + 8000 + 16_000)
        + Duration::from_secs(30) * 6;
    assert_eq!(
        result.elapsed, expected,
        "a pause after each of twelve losses"
    );
}

#[tokio::test]
async fn a_pause_github_asks_for_is_honoured() {
    let http = FakeHttp::default();
    http.reply_with(429, &[("retry-after", "120")], &json!({}));

    let result = listen(&http, Setting::default(), 1).await;

    assert_eq!(result.signals, [LOST], "a rate limit is waited out");
    assert_eq!(
        result.elapsed,
        Duration::from_secs(120),
        "the longer of the backoff and the pause asked for"
    );
}

#[tokio::test]
async fn an_expired_subscription_is_made_again_and_the_gap_is_announced() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    http.stream(FakeBody::ending(&[HEARTBEAT, EXPIRED]));
    http.reply(201, &json!({ "id": "sub_2" }));
    http.stream(FakeBody::ending(&[EVENT]));

    let result = listen(&http, Setting::default(), 4).await;

    assert_eq!(
        result.signals,
        [
            StreamSignal::Attached,
            StreamSignal::Detached(StreamLoss::SubscriptionEnded),
            StreamSignal::Attached,
            StreamSignal::Hint
        ],
        "events between the two subscriptions are lost, so the watch must be told"
    );
    assert_eq!(
        requests(&http),
        [
            "POST /event-subscriptions",
            "GET /event-subscriptions/sub_1/events",
            "POST /event-subscriptions",
            "GET /event-subscriptions/sub_2/events"
        ],
        "the new subscription's stream is the one attached"
    );
    assert_eq!(
        result.elapsed,
        Duration::ZERO,
        "expiry is not a fault to back off from"
    );
}
