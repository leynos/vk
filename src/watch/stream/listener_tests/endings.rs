//! Listener tests for endings that cannot be repaired: refusals, protocol
//! faults, and tokens that cannot be renewed.

use std::cell::RefCell;
use std::time::Duration;

use rstest::rstest;
use serde_json::{Value, json};

use super::{
    EXPIRED, HEARTBEAT, INSTALLATION, LOST, Setting, heard, listen, requests, subscribe_ok,
    with_listener,
};
use crate::watch::api::Secret;
use crate::watch::auth::AuthError;
use crate::watch::auth::fake::FakeProvider;
use crate::watch::budget::DeferralReason;
use crate::watch::budget::fake::{ClosedBudget, FakeCapability};
use crate::watch::http::fake::{FakeBody, FakeHttp};
use crate::watch::reducer::{StreamLoss, StreamSignal};
use crate::watch::stream::parser::MAX_FRAME_BYTES;

#[rstest]
#[case::expired_at_once(&[EXPIRED])]
#[case::gone_before_attaching(&[])]
#[tokio::test]
async fn a_subscription_that_will_not_stay_is_given_up(#[case] first_stream: &[&str]) {
    let http = FakeHttp::default();
    let gone = json!({ "message": "Not Found" });
    subscribe_ok(&http);
    if first_stream.is_empty() {
        http.refuse_stream(404, &gone);
    } else {
        http.stream(FakeBody::ending(first_stream));
    }
    subscribe_ok(&http);
    http.refuse_stream(404, &gone);

    let signals = heard(&http, 10).await;

    assert_eq!(
        signals.last(),
        Some(&StreamSignal::Unavailable(StreamLoss::NotFound)),
        "one fresh subscription is tried, not an endless series: {signals:?}"
    );
    assert_eq!(
        requests(&http).len(),
        4,
        "two subscriptions and two attempts to attach, then nothing"
    );
}

#[rstest]
#[case::deleted(
    r#"{"outcome":"subscription_ended","reason":"deleted"}"#,
    StreamLoss::SubscriptionEnded
)]
#[case::revoked(
    r#"{"outcome":"subscription_ended","reason":"access_revoked"}"#,
    StreamLoss::SubscriptionEnded
)]
#[case::unknown_reason(
    r#"{"outcome":"subscription_ended","reason":"novel"}"#,
    StreamLoss::SubscriptionEnded
)]
#[case::unknown_outcome(r#"{"outcome":"novel"}"#, StreamLoss::Protocol)]
#[case::unreadable("not json", StreamLoss::Protocol)]
#[tokio::test]
async fn an_ending_that_cannot_be_repaired_is_final(#[case] data: &str, #[case] loss: StreamLoss) {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    let end = format!("event: github.stream.end\ndata: {data}\n\n");
    http.stream(FakeBody::ending(&[HEARTBEAT, &end]));

    let signals = heard(&http, 10).await;

    assert_eq!(
        signals,
        [StreamSignal::Attached, StreamSignal::Unavailable(loss)],
        "nothing is attached again after {data}"
    );
    assert_eq!(requests(&http).len(), 2, "and nothing more is requested");
}

#[tokio::test]
async fn a_frame_too_large_to_be_an_event_ends_listening() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    let flood = "x".repeat(MAX_FRAME_BYTES + 1);
    http.stream(FakeBody::ending(&["data: ", &flood]));

    let signals = heard(&http, 10).await;

    assert_eq!(
        signals,
        [
            StreamSignal::Attached,
            StreamSignal::Unavailable(StreamLoss::Protocol)
        ],
        "an unbounded frame is not buffered and not retried"
    );
}

#[tokio::test]
async fn an_account_outside_the_preview_is_remembered() {
    let http = FakeHttp::default();
    http.reply(
        403,
        &json!({ "message": "Event subscriptions are not enabled for this account." }),
    );

    let result = listen(&http, Setting::default(), 10).await;

    assert_eq!(
        result.signals,
        [StreamSignal::Unavailable(StreamLoss::NotEnabled)],
        "there is no stream to be had"
    );
    assert_eq!(result.noted, [INSTALLATION], "and the host remembers it");
}

#[tokio::test]
async fn a_remembered_finding_costs_no_request() {
    let http = FakeHttp::default();
    let setting = Setting {
        capability: FakeCapability {
            disabled: RefCell::new(vec![INSTALLATION]),
        },
        ..Setting::default()
    };

    let result = listen(&http, setting, 10).await;

    assert_eq!(
        result.signals,
        [StreamSignal::Unavailable(StreamLoss::NotEnabled)],
        "the answer is the remembered one"
    );
    assert_eq!(http.sent(), [], "GitHub is not asked again");
}

#[rstest]
#[case::limit(422, json!({ "message": "Subscription limit exceeded" }), StreamLoss::SubscriptionLimit)]
#[case::forbidden(403, json!({ "message": "Resource not accessible by integration" }), StreamLoss::Forbidden)]
#[case::not_found(404, json!({ "message": "Not Found" }), StreamLoss::NotFound)]
#[tokio::test]
async fn other_refusals_are_final_but_not_remembered(
    #[case] status: u16,
    #[case] body: Value,
    #[case] loss: StreamLoss,
) {
    let http = FakeHttp::default();
    http.reply(status, &body);

    let result = listen(&http, Setting::default(), 10).await;

    assert_eq!(
        result.signals,
        [StreamSignal::Unavailable(loss)],
        "HTTP {status} ends listening"
    );
    assert_eq!(
        result.noted,
        Vec::<u64>::new(),
        "only the exact not-enabled refusal says anything about the account"
    );
}

#[tokio::test]
async fn a_success_that_is_not_a_stream_is_a_protocol_fault() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    http.refuse_stream(200, &json!({ "events": [] }));

    let signals = heard(&http, 10).await;

    assert_eq!(
        signals,
        [StreamSignal::Unavailable(StreamLoss::Protocol)],
        "a JSON body is never read as if it were events"
    );
}

#[tokio::test]
async fn a_deferred_request_is_retried_and_named() {
    let http = FakeHttp::default();
    let budget = ClosedBudget(DeferralReason::Reserve);
    let setting = Setting {
        budget: Some(&budget),
        ..Setting::default()
    };

    let result = listen(&http, setting, 3).await;

    assert_eq!(
        result.signals,
        [StreamSignal::Detached(StreamLoss::Deferred); 3],
        "the shared budget may admit the request later"
    );
    assert_eq!(http.sent(), [], "nothing is sent while it does not");
}

#[rstest]
#[case::refused(
    AuthError::AppRejected,
    StreamSignal::Unavailable(StreamLoss::Forbidden)
)]
#[case::signing(AuthError::Signing, StreamSignal::Unavailable(StreamLoss::Forbidden))]
#[case::unreachable(AuthError::Unavailable, LOST)]
#[tokio::test]
async fn a_token_that_cannot_be_renewed_decides_the_outcome(
    #[case] error: AuthError,
    #[case] expected: StreamSignal,
) {
    let http = FakeHttp::default();
    let setting = Setting {
        provider: FakeProvider::failing(error),
        // Inside the renewal margin, so a replacement is asked for first.
        token_seconds: 60,
        ..Setting::default()
    };

    let result = listen(&http, setting, 1).await;

    assert_eq!(
        result.signals,
        [expected],
        "the listener ends as the renewal did"
    );
    assert_eq!(http.sent(), [], "no request is made without a valid token");
}

#[tokio::test]
async fn invalid_renewal_preserves_the_machine_reason() {
    let http = FakeHttp::default();
    let setting = Setting {
        provider: FakeProvider::failing(AuthError::InvalidRequest),
        token_seconds: 60,
        ..Setting::default()
    };
    let result = listen(&http, setting, 1).await;
    let [StreamSignal::Unavailable(loss)] = result.signals.as_slice() else {
        panic!("invalid renewal must stop the stream");
    };
    assert_eq!(
        loss.as_str(),
        "event_stream_forbidden",
        "keep the renewal reason stable"
    );
    assert!(
        loss.describe().contains("could not build"),
        "explain the local failure"
    );
    assert_eq!(http.sent(), [], "no request without a token");
}

#[tokio::test]
async fn a_stream_is_reopened_with_the_renewed_token_when_renewal_falls_due() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    http.stream(FakeBody::silent(&[HEARTBEAT]));
    http.stream(FakeBody::silent(&[HEARTBEAT]));
    let setting = Setting {
        // Renewal falls due in half a minute, before the stream counts as idle.
        token_seconds: 5 * 60 + 30,
        ..Setting::default()
    };

    let result = listen(&http, setting, 3).await;

    assert_eq!(
        result.signals,
        [
            StreamSignal::Attached,
            StreamSignal::Detached(StreamLoss::TokenRenewal),
            StreamSignal::Attached
        ],
        "the gap is announced, so that the pull request is read again"
    );
    let tokens: Vec<String> = http
        .sent()
        .into_iter()
        .filter(|sent| sent.url.ends_with("/events"))
        .map(|sent| sent.authorization)
        .collect();
    assert_eq!(
        tokens,
        ["Bearer ghs_token", "Bearer ghs_renewed"],
        "the stream is not left attached with a token that is about to expire"
    );
}

#[tokio::test]
async fn a_stream_keeps_the_renewal_deadline_of_the_token_that_opened_it() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    http.stream(FakeBody::silent(&[]));
    let setting = Setting {
        // Renewal falls due in half a minute.
        token_seconds: 5 * 60 + 30,
        ..Setting::default()
    };

    let (renewed, next) = with_listener(&http, &setting, async |rig| {
        let Ok(mut attached) = rig.listener.attach(&mut None).await else {
            panic!("the stream opens with the first token");
        };
        // A snapshot read of the same pull request renews the shared token
        // before the listener next looks at it.
        rig.clock.advance(Duration::from_secs(31));
        let renewed = rig.tokens.fresh().await;
        let next = rig.listener.next_chunk(&mut attached).await;
        (renewed, next.map(|_| ()))
    })
    .await;

    assert_eq!(
        renewed,
        Ok(Secret::installation_token("ghs_renewed".to_owned(), 42)),
        "the other reader renews the token"
    );
    assert_eq!(
        next,
        Err(StreamLoss::TokenRenewal),
        "the stream still rides on the old token, whatever the shared holder now has"
    );
}

#[tokio::test]
async fn renewal_that_is_due_wins_over_data_that_is_ready() {
    let http = FakeHttp::default();
    subscribe_ok(&http);
    // A stream that always has another piece ready.
    http.stream(FakeBody::silent(&[HEARTBEAT, HEARTBEAT]));
    let setting = Setting {
        token_seconds: 5 * 60 + 30,
        ..Setting::default()
    };

    let (before, after) = with_listener(&http, &setting, async |rig| {
        let Ok(mut attached) = rig.listener.attach(&mut None).await else {
            panic!("the stream opens with the first token");
        };
        let before = rig.listener.next_chunk(&mut attached).await;
        rig.clock.advance(Duration::from_secs(30));
        let after = rig.listener.next_chunk(&mut attached).await;
        (before.map(|_| ()), after.map(|_| ()))
    })
    .await;

    assert_eq!(before, Ok(()), "data is read while the token is good");
    assert_eq!(
        after,
        Err(StreamLoss::TokenRenewal),
        "a busy stream must not keep the connection on a token past its deadline"
    );
}
