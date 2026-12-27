//! Verify the preference-loading deadline without relying on filesystem timing.

use crate::reply::outcome::{FailureClass, RecoveryContext, WriteState};
use std::time::Duration;

use tokio::time::Instant;

use super::{ReplyArgs, load_preferences};

#[tokio::test(start_paused = true)]
async fn stalled_selected_configuration_obeys_the_cli_deadline() {
    let cli = ReplyArgs {
        timeout: Some("1s".into()),
        json: true,
        ..ReplyArgs::default()
    };
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let start = Instant::now();
    let pending = tokio::spawn(async move {
        let cancel = crate::reply::runtime::cancellation(std::future::pending());
        load_preferences(cli, start, &cancel, move |args| {
            let _ = entered.send(());
            // Real time is only a safety backstop if scheduling regresses.
            let _ = wait.recv_timeout(Duration::from_secs(5));
            Ok(args.clone())
        })
        .await
    });
    started
        .await
        .expect("the selected loader should have started");
    tokio::time::advance(Duration::from_secs(1)).await;
    let failure = pending
        .await
        .expect("deadline task")
        .expect_err("the read is still blocked");
    release
        .send(())
        .expect("the blocking read must still be waiting");
    assert_eq!(
        failure.class.as_str(),
        "timeout",
        "a stalled configuration must time out"
    );
    assert_eq!(
        failure.write_state.as_str(),
        "not_posted",
        "loading must precede dispatch"
    );
}

#[rstest::rstest]
#[case(None, "00000000-0000-0000-0000-000000000000")]
#[case(
    Some("6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a"),
    "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a"
)]
#[tokio::test]
async fn tracking_source_is_injected(#[case] supplied: Option<&str>, #[case] expected: &str) {
    let command = super::Invocation {
        cli: ReplyArgs {
            reference: "https://github.com/acme/widgets/pull/123#issuecomment-42".into(),
            message: Some("Applied.".into()),
            tracking_id: supplied.map(str::to_owned),
            ..ReplyArgs::default()
        },
        prefs: ReplyArgs::default(),
        global: super::GlobalArgs::default(),
        generate: uuid::Uuid::nil,
    };
    let reference = super::resolve_reference(&command, failing_discovery)
        .await
        .expect("an absolute URL must bypass Git");
    let input = super::inputs(command, reference, || {
        panic!("literal message must bypass stdin")
    })
    .expect("valid command");
    assert_eq!(
        input.tracking_id, expected,
        "the caller takes precedence over generation"
    );
    assert_eq!(
        input.explicit_tracking_id,
        supplied.is_some(),
        "only caller IDs trigger duplicate lookup"
    );
}

#[rstest::rstest]
#[case(WriteState::Unknown, "outcome=unverified_unknown")]
#[case(WriteState::Posted, "outcome=unverified_posted")]
#[case(WriteState::NotPosted, "outcome=unverified_not_posted")]
#[tokio::test]
async fn unverified_metrics_preserve_write_state(
    #[case] state: WriteState,
    #[case] expected: &str,
) {
    let observations = crate::cli_common::metrics::recorded("vk_reply_attempts_total", || async {
        let failure = super::Failure::unverified("test_failure", state);
        super::telemetry::record_attempt(super::CommentKind::Inline, &Err(failure));
    })
    .await;
    assert!(
        observations
            .iter()
            .any(|(labels, value)| *value > 0 && labels.iter().any(|label| label == expected)),
        "expected a positive attempt sample labelled {expected}"
    );
}

/// Expose accidental Git lookups as deterministic failures.
fn failing_discovery() -> futures::future::BoxFuture<'static, Result<Option<String>, super::Failure>>
{
    Box::pin(async {
        Err(super::Failure::new(
            FailureClass::Failed,
            "repository_discovery_failed",
        ))
    })
}

#[rstest::rstest]
#[case("#issuecomment-42", None, Some("repository_discovery_failed"))]
#[case("#issuecomment-42", Some("acme/widgets"), None)]
#[case("#bad", None, Some("invalid_reference"))]
#[tokio::test]
async fn only_valid_short_references_need_git(
    #[case] reference: &str,
    #[case] repo: Option<&str>,
    #[case] expected: Option<&str>,
) {
    let command = super::Invocation {
        cli: ReplyArgs {
            reference: reference.into(),
            repo: repo.map(str::to_owned),
            ..ReplyArgs::default()
        },
        prefs: ReplyArgs::default(),
        global: super::GlobalArgs::default(),
        generate: uuid::Uuid::nil,
    };
    let result = super::resolve_reference(&command, failing_discovery).await;
    assert_eq!(
        result.err().map(|error| error.code),
        expected,
        "wrong checkout dependency for {reference}"
    );
}

#[rstest::rstest]
#[case::stdout(None, 1000, Some(1000))]
#[case::stderr(Some(100), 1000, Some(600))]
#[case::capped(Some(100), 550, Some(550))]
#[case::expired_warning(Some(100), 500, None)]
#[case::expired_result(None, 500, None)]
#[tokio::test(start_paused = true)]
async fn output_uses_invocation_clock(
    #[case] grace: Option<u64>,
    #[case] limit: u64,
    #[case] expected: Option<u64>,
) {
    let start = Instant::now();
    let cancel = crate::reply::runtime::cancellation(std::future::pending());
    let streams = super::Streams::terminal();
    let delivery = super::Delivery {
        streams: &streams,
        json: false,
        limit: start + Duration::from_millis(limit),
        cancel: &cancel,
        now: || Instant::now() + Duration::from_millis(500),
    };
    assert_eq!(
        delivery.deadline(grace.map(Duration::from_millis)),
        expected.map(|ms| start + Duration::from_millis(ms)),
        "output must respect the injected time and stream cap"
    );
}

#[rstest::rstest]
#[case::machine(true, true)]
#[case::human_self(false, true)]
#[case::human_other(false, false)]
#[tokio::test]
async fn diagnostic_keeps_write_state_on_injected_streams(
    #[case] json: bool,
    #[case] same_author: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let streams = super::Streams {
        input: || Box::new(&b"Example"[..]),
        output: std::sync::Arc::new(|_| panic!("failures cannot emit results")),
        error: std::sync::Arc::new(move |bytes| {
            sender.send(bytes.to_vec()).map_err(std::io::Error::other)
        }),
    };
    let body = super::read_body(std::path::Path::new("-"), streams.input).expect("injected stdin");
    assert_eq!(body, "Example", "dash reads stdin");
    let cancel = crate::reply::runtime::cancellation(std::future::pending());
    let delivery = super::Delivery {
        json,
        streams: &streams,
        limit: Instant::now() + Duration::from_secs(2),
        cancel: &cancel,
        now: Instant::now,
    };
    let failure = super::Failure::unverified("write_outcome_unknown", WriteState::Unknown)
        .with_context(RecoveryContext {
            author_is_reply_author: same_author,
            ..Default::default()
        });
    let status = delivery.complete(Err(failure.into()), "run", None).await;
    let bytes = receiver.recv_timeout(Duration::from_secs(1))?;
    assert_eq!(status, 5, "uncertain writes require operator attention");
    if json {
        let record: serde_json::Value = serde_json::from_slice(&bytes)?;
        assert_eq!(
            record.get("write_state").ok_or("missing write_state")?,
            "unknown",
            "retain uncertainty"
        );
    } else {
        assert!(
            std::str::from_utf8(&bytes)?.contains("unknown"),
            "retain uncertainty"
        );
    }
    let warning = receiver
        .try_recv()
        .ok()
        .map(String::from_utf8)
        .transpose()?;
    if same_author && !json {
        assert!(
            warning.is_some_and(|text| text.contains("also wrote the target comment")),
            "human output needs a same-author warning without tracing"
        );
    } else {
        assert!(
            warning.is_none(),
            "extra warning in machine or other-author output"
        );
    }
    Ok(())
}

#[rstest::rstest]
#[case::json(true, "1")]
#[case::disabled(false, "0")]
fn inactive_trace_never_installs_globals(#[case] json: bool, #[case] setting: &str) {
    let env = ortho_config::MapEnv::new().with_var("VK_REPLY_TRACE", setting);
    let trace = super::telemetry::start(json, &env, || {
        panic!("inactive trace must not install globals")
    });
    assert!(trace.is_none(), "inactive trace cannot produce a collector");
}
