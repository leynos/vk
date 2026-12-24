//! Tests for App GraphQL retries, redaction, and mutation outcomes.

use std::path::PathBuf;
use std::time::Duration;

use graphql_client::GraphQLQuery;
use octocrab::jsonwebtoken::EncodingKey;
use ortho_config::MapEnv;
use serde_json::{Value, json};

use super::{AppGraphql, AppRuntime, AppRuntimeParts, MAX_READ_ATTEMPTS, READ_RETRY_BASE_DELAY};
use crate::VkError;
use crate::api::{GraphqlExecutor, Transcript, open_transcript};
use crate::fs_access::read_to_string;
use crate::github_app::api::{ApiOrigin, Secret};
use crate::github_app::budget::{LedgerStore, Reserves};
use crate::github_app::clock::Clock;
use crate::github_app::clock::fake::FakeClock;
use crate::github_app::host_config::HostConfig;
use crate::github_app::http::{HttpError, fake::FakeHttp};
use crate::github_app::permissions::PR_COMMAND_PERMISSIONS;

/// Minimal paginated operation used to exercise the executor trait.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/test_pagination.graphql",
    variables_derives = "Clone",
    response_derives = "Debug, Clone, PartialEq"
)]
struct PageTestQuery;

/// A successful GraphQL response with the given data.
fn ok_body(data: &Value) -> Value {
    json!({ "data": data })
}

/// Build a runtime using `http`, a temporary ledger, and a deterministic clock.
fn runtime(http: FakeHttp, state_dir: &std::path::Path) -> AppRuntime<FakeHttp, FakeClock> {
    let env = MapEnv::new().with_var("XDG_STATE_HOME", state_dir);
    AppRuntime::new(AppRuntimeParts {
        host: HostConfig {
            app_id: "42".to_owned(),
            private_key_path: PathBuf::from("unused.pem"),
            api_origin: ApiOrigin::github(),
            poll_min: Duration::from_secs(60),
            poll_max: Duration::from_secs(120),
            reserves: Reserves {
                rest: 0,
                graphql: 0,
            },
        },
        key: EncodingKey::from_secret(b"unused-test-key"),
        http,
        clock: FakeClock::new(),
        store: LedgerStore::locate(&env),
    })
}

/// Build a client with a test token for `runtime`.
fn client(
    runtime: &AppRuntime<FakeHttp, FakeClock>,
    transcript: Option<Transcript>,
) -> AppGraphql<'_, FakeHttp, FakeClock> {
    AppGraphql {
        runtime,
        token: Secret::installation_token("ghs_test".to_owned(), 99),
        transcript,
        permissions: PR_COMMAND_PERMISSIONS,
    }
}

/// A minimal GraphQL payload containing a sentinel variable.
fn payload() -> Value {
    json!({
        "query": "query TestOp { viewer { login } }",
        "variables": { "secret": "payload-sentinel" }
    })
}

#[tokio::test]
async fn reads_retry_transient_transport_failure() {
    let http = FakeHttp::default();
    http.fail(HttpError::Transport)
        .reply(200, &ok_body(&json!({ "viewer": { "login": "octo" } })));
    let temp = tempfile::tempdir().expect("create state directory");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, None);

    let value = client
        .read::<Value>(&payload(), "TestOp")
        .await
        .expect("the second attempt succeeds");

    assert_eq!(value, json!({ "viewer": { "login": "octo" } }));
    assert_eq!(
        runtime.http.sent().len(),
        2,
        "the read is retried after a transport failure"
    );
    assert_eq!(
        runtime.clock.elapsed(),
        READ_RETRY_BASE_DELAY,
        "the retry uses the bounded backoff"
    );
}

#[tokio::test]
async fn reads_retry_server_error_response() {
    let http = FakeHttp::default();
    http.reply(503, &json!({ "message": "unavailable" }))
        .reply(200, &ok_body(&json!({ "viewer": null })));
    let temp = tempfile::tempdir().expect("create state directory");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, None);

    let _ = client
        .read::<Value>(&payload(), "TestOp")
        .await
        .expect("the server error is retried");

    assert_eq!(
        runtime.http.sent().len(),
        2,
        "a 503 response is retried once before success"
    );
}

#[tokio::test]
async fn reads_stop_at_the_retry_bound() {
    let http = FakeHttp::default();
    for _ in 0..=MAX_READ_ATTEMPTS {
        http.reply(503, &json!({ "message": "unavailable" }));
    }
    let temp = tempfile::tempdir().expect("create state directory");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, None);

    let error = client
        .read::<Value>(&payload(), "TestOp")
        .await
        .expect_err("the transient failure exhausts retries");

    assert!(
        error.to_string().contains("server error HTTP 503"),
        "the error names the server status: {error}"
    );
    assert_eq!(
        runtime.http.sent().len(),
        MAX_READ_ATTEMPTS,
        "no attempt is made beyond the retry bound"
    );
}

/// Failure shapes whose response text could echo the installation token.
#[derive(Clone, Copy)]
enum RedactionCase {
    /// A non-success HTTP status.
    HttpRefusal,
    /// A successful HTTP response carrying GraphQL errors.
    GraphqlErrors,
}

impl RedactionCase {
    /// The status and response body for this failure shape.
    fn reply(self) -> (u16, Value) {
        match self {
            Self::HttpRefusal => (403, json!({ "message": "echoed ghs_echoed_token" })),
            Self::GraphqlErrors => (
                200,
                json!({ "errors": [{ "message": "echoed ghs_echoed_token" }] }),
            ),
        }
    }

    /// The sanitized cause shown to the caller.
    const fn expected_cause(self) -> &'static str {
        match self {
            Self::HttpRefusal => "GitHub refused the operation",
            Self::GraphqlErrors => "GraphQL error",
        }
    }
}

#[tokio::test]
async fn responses_echoing_a_token_are_redacted_and_not_transcribed() {
    for case in [RedactionCase::HttpRefusal, RedactionCase::GraphqlErrors] {
        let http = FakeHttp::default();
        let (status, body) = case.reply();
        http.reply(status, &body);
        let temp = tempfile::tempdir().expect("create test directory");
        let transcript_path = temp.path().join("transcript.jsonl");
        let transcript = open_transcript(Some(transcript_path.clone())).expect("open transcript");
        let runtime = runtime(http, temp.path());
        let client = client(&runtime, transcript);

        let error = client
            .read::<Value>(&payload(), "TestOp")
            .await
            .expect_err("the failure response fails the operation");

        assert!(
            error.to_string().contains(case.expected_cause()),
            "the error names the cause: {error}"
        );
        assert!(
            !error.to_string().contains("ghs_echoed_token"),
            "the error does not quote the response body: {error}"
        );
        let recorded = read_to_string(&transcript_path).expect("read transcript");
        assert!(
            !recorded.contains("ghs_echoed_token")
                && !recorded.contains("payload-sentinel")
                && !recorded.contains("\"request\"")
                && !recorded.contains("\"response\""),
            "the transcript records metadata only: {recorded}"
        );
        assert!(
            recorded.contains("\"operation\":\"TestOp\"")
                && recorded.contains(&format!("\"status\":{status}")),
            "the transcript records operation and status: {recorded}"
        );
        assert_eq!(runtime.http.sent().len(), 1, "a refusal is not retried");
    }
}

#[tokio::test]
async fn mutation_reports_uncertain_outcome_when_response_is_lost() {
    let http = FakeHttp::default();
    http.fail(HttpError::Timeout);
    let temp = tempfile::tempdir().expect("create state directory");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, None);

    let error = client
        .mutate::<Value>(&payload(), "ResolveMutation")
        .await
        .expect_err("a lost mutation response is uncertain");

    assert!(
        matches!(error, VkError::AppMutationUncertain(_)),
        "the error is an uncertain mutation outcome: {error:?}"
    );
    assert!(
        error
            .to_string()
            .contains("check the review thread before retrying"),
        "the error tells the caller what to check: {error}"
    );
    assert_eq!(
        runtime.http.sent().len(),
        1,
        "a mutation is never retried automatically"
    );
}

#[tokio::test]
async fn transcript_records_only_operation_and_status() {
    let http = FakeHttp::default();
    http.reply(
        200,
        &ok_body(&json!({ "viewer": { "login": "response-sentinel" } })),
    );
    let temp = tempfile::tempdir().expect("create test directory");
    let transcript_path = temp.path().join("transcript.jsonl");
    let transcript = open_transcript(Some(transcript_path.clone())).expect("open transcript");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, transcript);

    let _ = client
        .read::<Value>(&payload(), "TestOp")
        .await
        .expect("the read succeeds");

    let recorded = read_to_string(&transcript_path).expect("read transcript");
    let entry: Value = serde_json::from_str(recorded.trim()).expect("transcript line is JSON");
    assert_eq!(
        entry,
        json!({ "operation": "TestOp", "status": 200 }),
        "metadata-only transcript entry"
    );
    assert!(
        !recorded.contains("response-sentinel") && !recorded.contains("payload-sentinel"),
        "neither request variables nor response content are recorded: {recorded}"
    );
}

#[tokio::test]
async fn executor_mutation_uses_one_attempt_and_reports_uncertainty() {
    let http = FakeHttp::default();
    http.fail(HttpError::Transport);
    let temp = tempfile::tempdir().expect("create state directory");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, None);

    let error = <AppGraphql<'_, FakeHttp, FakeClock> as GraphqlExecutor>::run_mutation_as::<
        PageTestQuery,
        Value,
    >(&client, page_test_query::Variables { cursor: None })
    .await
    .expect_err("a lost mutation response is uncertain");

    assert!(
        matches!(error, VkError::AppMutationUncertain(_)),
        "the executor preserves uncertainty through its trait method: {error:?}"
    );
    assert_eq!(
        runtime.http.sent().len(),
        1,
        "the trait mutation path never retries"
    );
}
