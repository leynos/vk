//! Serialized machine diagnostics for every non-success exit class.
//!
//! The executable suite checks which upstream events select each class.
//! These snapshots guard the schema, safe messages and optional recovery fields.

use crate::reply::Failure;
use crate::reply::outcome::{FailureClass, RecoveryContext, WriteState};

/// Model representative failures including both optional recovery fields.
fn failures() -> [(u8, Failure); 9] {
    let unknown = Failure::unverified("write_outcome_unknown", WriteState::Unknown).with_context(
        RecoveryContext {
            tracking_id: Some("6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a".into()),
            ..Default::default()
        },
    );
    let mut limited = Failure::new(FailureClass::RateLimited, "rate_limited");
    limited.mark_retryable();
    limited.set_retry_after(Some(60));
    [
        (1, Failure::new(FailureClass::Failed, "rejected")),
        (2, Failure::usage("invalid_body")),
        (3, Failure::authentication("authentication_failed")),
        (4, Failure::target("target_gone")),
        (5, unknown),
        (6, limited),
        (
            7,
            Failure::new(FailureClass::UpstreamUnavailable, "server_error"),
        ),
        (8, Failure::new(FailureClass::Timeout, "deadline_exceeded")),
        (130, Failure::new(FailureClass::Interrupted, "interrupted")),
    ]
}

#[test]
fn diagnostic_documents_by_exit_class() {
    let mut lines = Vec::new();
    for (exit, failure) in failures() {
        let failure = crate::reply::entry::diagnostic::Diagnostic::from(&failure);
        assert_eq!(failure.exit_code, exit, "wrong process exit class");
        assert_eq!(
            failure.kind, "vk.reply.diagnostic",
            "errors have their own document type"
        );
        lines.push(serde_json::to_string(&failure).expect("serialize machine diagnostic"));
    }
    insta::assert_snapshot!(lines.join("\n"), @r#"
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"failed","code":"rejected","exit_code":1,"retryable":false,"message":"rejected","write_state":"not_posted"}
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"usage","code":"invalid_body","exit_code":2,"retryable":false,"message":"Supply non-empty UTF-8 text of at most 60,000 bytes without NUL or tracking markers.","write_state":"not_posted"}
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"authentication","code":"authentication_failed","exit_code":3,"retryable":false,"message":"authentication_failed","write_state":"not_posted"}
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"target_unavailable","code":"target_gone","exit_code":4,"retryable":false,"message":"target_gone","write_state":"not_posted"}
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"outcome_unverified","code":"write_outcome_unknown","exit_code":5,"retryable":false,"message":"Check the discussion before retrying. Reuse this tracking ID and body.","write_state":"unknown","tracking_id":"6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a"}
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"rate_limited","code":"rate_limited","exit_code":6,"retryable":true,"message":"GitHub has rate-limited this request.","write_state":"not_posted","retry_after_seconds":60}
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"upstream_unavailable","code":"server_error","exit_code":7,"retryable":false,"message":"server_error","write_state":"not_posted"}
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"timeout","code":"deadline_exceeded","exit_code":8,"retryable":false,"message":"deadline_exceeded","write_state":"not_posted"}
    {"schema_version":"1","kind":"vk.reply.diagnostic","class":"interrupted","code":"interrupted","exit_code":130,"retryable":false,"message":"interrupted","write_state":"not_posted"}
    "#);
}
