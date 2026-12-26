//! Unit tests for the shared GraphQL client builder.

use super::build_graphql_client;
use crate::api::GraphQlError;
use tempfile::tempdir;

#[test]
fn falls_back_to_unrecorded_client_when_transcript_cannot_be_created() {
    let directory = tempdir().expect("create temp directory");
    let transcript = directory.path().join("missing").join("graphql.jsonl");

    let client = build_graphql_client("token", Some(&transcript), &super::Endpoint::default());

    assert!(
        client.is_ok(),
        "client construction must fall back when the transcript cannot be created"
    );
}

#[test]
fn propagates_construction_error_when_retry_without_transcript_also_fails() {
    let error = build_graphql_client("invalid\nheader", None, &super::Endpoint::default())
        .err()
        .expect("client construction must fail for an invalid header token");

    match error {
        GraphQlError::RequestBuild { context, .. } => assert!(
            context.contains("parse Authorization header"),
            "unexpected error context: {context}"
        ),
        other => panic!("expected request context error, got {other:?}"),
    }
}

#[test]
fn invalid_credentials_do_not_create_a_transcript() {
    let directory = tempdir().expect("create temp directory");
    let transcript = directory.path().join("graphql.jsonl");

    let error = build_graphql_client(
        "invalid\nheader",
        Some(&transcript),
        &super::Endpoint::default(),
    )
    .err()
    .expect("invalid header must reject the client");

    assert!(
        matches!(error, GraphQlError::RequestBuild { .. }),
        "invalid credentials must fail during header construction"
    );
    assert!(
        !transcript.exists(),
        "the client must validate credentials before opening a transcript"
    );
}
