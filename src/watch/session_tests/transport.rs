//! Session tests for a watch that listens for events, or cannot.

use rstest::rstest;
use serde_json::{Value, json};

use super::{one_check, plan, run, single_document};
use crate::cli_args::TransportPolicy;
use crate::github_app::auth::fake::FakeProvider;
use crate::github_app::http::fake::{FakeBody, FakeHttp};
use crate::watch::diagnostic::DiagnosticClass;
use crate::watch::plan::OutputMode;

/// GitHub's refusal to an account outside the preview.
fn not_enabled() -> Value {
    json!({
        "message": "Event subscriptions are not enabled for this account.",
        "errors": [{ "resource": "EventSubscription", "code": "not_enabled" }]
    })
}

/// Script a subscription whose stream attaches and then only heartbeats.
fn attach(http: &FakeHttp) {
    http.reply(201, &json!({ "id": "sub_1" }));
    http.stream(FakeBody::silent(&[": heartbeat\n\n"]));
}

/// Script a passing pull request: the read and its verification.
fn pass(http: &FakeHttp) {
    http.reply(200, &one_check("COMPLETED", Some("SUCCESS")))
        .reply(200, &one_check("COMPLETED", Some("SUCCESS")));
}

#[tokio::test]
async fn an_attached_stream_is_named_in_the_result() {
    let http = FakeHttp::default();
    attach(&http);
    pass(&http);
    let plan = plan(|args| args.transport = None);

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Json,
    )
    .await;

    assert_eq!(ran.result, Ok(0), "the checks pass");
    let document = single_document(&ran.stdout);
    assert_eq!(
        document.get("transport"),
        Some(&json!("sse")),
        "the result says how changes were being learned of"
    );
    assert_eq!(
        (
            document.pointer("/requests/rest"),
            document.pointer("/requests/graphql")
        ),
        (Some(&json!(2)), Some(&json!(2))),
        "the subscription and the stream are counted beside the two reads"
    );
    let paths: Vec<String> = http.sent().iter().map(|sent| sent.url.clone()).collect();
    assert_eq!(
        paths.first().map(String::as_str),
        Some("https://api.github.com/event-subscriptions"),
        "the stream is asked for before anything is read: {paths:?}"
    );
}

#[rstest]
#[case::by_default(None)]
#[case::when_asked_for_auto(Some(TransportPolicy::Auto))]
#[tokio::test]
async fn an_account_outside_the_preview_is_polled(#[case] transport: Option<TransportPolicy>) {
    let http = FakeHttp::default();
    http.reply(403, &not_enabled());
    pass(&http);
    let plan = plan(|args| args.transport = transport);

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Json,
    )
    .await;

    assert_eq!(
        ran.result,
        Ok(0),
        "the verdict does not depend on the preview"
    );
    let document = single_document(&ran.stdout);
    assert_eq!(
        (
            document.get("transport"),
            document.pointer("/requests/rest")
        ),
        (Some(&json!("poll")), Some(&json!(1))),
        "one request found out, and the watch polled"
    );
}

#[tokio::test]
async fn a_polling_watch_never_asks_for_a_stream() {
    let http = FakeHttp::default();
    pass(&http);
    let plan = plan(|args| args.transport = Some(TransportPolicy::Poll));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Json,
    )
    .await;

    assert_eq!(ran.result, Ok(0), "the checks pass");
    let document = single_document(&ran.stdout);
    assert_eq!(
        (
            document.get("transport"),
            document.pointer("/requests/rest")
        ),
        (Some(&json!("poll")), Some(&json!(0))),
        "--transport poll spends nothing on the preview"
    );
}

#[tokio::test]
async fn a_required_stream_that_is_refused_ends_the_watch_unread() {
    let http = FakeHttp::default();
    http.reply(403, &not_enabled());
    pass(&http);
    let plan = plan(|args| args.transport = Some(TransportPolicy::Sse));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Json,
    )
    .await;

    let diagnostic = ran.result.expect_err("no verdict is given");
    assert_eq!(
        (diagnostic.class, diagnostic.code),
        (
            DiagnosticClass::ObservationUnavailable,
            "transport_unavailable"
        ),
        "the caller asked for a stream and is told there is none"
    );
    assert!(
        diagnostic.message.contains("event_streams_not_enabled"),
        "the reason is named: {}",
        diagnostic.message
    );
    assert_eq!(ran.stdout, "", "nothing on stdout claims a result");
    assert_eq!(
        http.sent().len(),
        1,
        "a passing pull request is not read through a transport that was refused"
    );
}

#[rstest]
#[case::listening(true, "session_human_listening")]
#[case::not_enabled(false, "session_human_not_enabled")]
#[tokio::test]
async fn a_person_is_told_how_the_watch_learns_of_changes(
    #[case] is_enrolled: bool,
    #[case] snapshot: &str,
) {
    let http = FakeHttp::default();
    if is_enrolled {
        attach(&http);
    } else {
        http.reply(403, &not_enabled());
    }
    pass(&http);
    let plan = plan(|args| args.transport = None);

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Human,
    )
    .await;

    assert_eq!(ran.result, Ok(0), "the checks pass");
    insta::assert_snapshot!(snapshot, ran.stdout);
}

#[tokio::test]
async fn a_progress_stream_names_its_transport_on_the_first_record() {
    let http = FakeHttp::default();
    attach(&http);
    pass(&http);
    let plan = plan(|args| {
        args.transport = None;
        args.json = true;
        args.stream = true;
    });

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan,
        OutputMode::Json,
    )
    .await;

    let first: Value = serde_json::from_str(ran.stdout.lines().next().unwrap_or_default())
        .expect("the first line is a JSON document");
    assert_eq!(
        (first.get("event"), first.get("transport")),
        (Some(&json!("started")), Some(&json!("sse"))),
        "a consumer knows from the first record whether events are being heard"
    );
}
