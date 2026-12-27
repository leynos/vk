//! End-to-end tests for the `vk issue` GraphQL workflow.

use super::common::*;
use assert_cmd::prelude::*;
use predicates::str::contains;
use serde_json::{Value, json};

/// Verify the typed issue operation and its request variables.
fn assert_issue_request(request: &Value) {
    assert_eq!(
        request.pointer("/operationName"),
        Some(&json!("IssueQuery"))
    );
    assert_eq!(request.pointer("/variables/owner"), Some(&json!("owner")));
    assert_eq!(
        request.pointer("/variables/name"),
        Some(&json!("repository"))
    );
    assert_eq!(request.pointer("/variables/number"), Some(&json!(42)));
}

#[tokio::test]
async fn issue_prints_title_and_body_from_the_typed_operation() {
    let (addr, handler, shutdown) = start_mitm_capture().await.expect("start server");
    set_sequential_responder_with_assert(
        &handler,
        vec![
            json!({
                "data": {"repository": {"issue": {
                    "title": "Issue title",
                    "body": "Issue body"
                }}}
            })
            .to_string(),
        ],
        assert_issue_request,
    );

    tokio::task::spawn_blocking(move || {
        vk_cmd(addr)
            .args(["issue", "https://github.com/owner/repository/issues/42"])
            .assert()
            .success()
            .stdout(contains("Issue title"))
            .stdout(contains("Issue body"));
    })
    .await
    .expect("spawn blocking");
    shutdown.shutdown().await;
}

#[tokio::test]
async fn issue_reports_a_missing_issue_node() {
    let (addr, handler, shutdown) = start_mitm_capture().await.expect("start server");
    set_sequential_responder_with_assert(
        &handler,
        vec![json!({"data": {"repository": {"issue": null}}}).to_string()],
        assert_issue_request,
    );

    tokio::task::spawn_blocking(move || {
        vk_cmd(addr)
            .args(["issue", "https://github.com/owner/repository/issues/42"])
            .assert()
            .failure()
            .stderr(contains("issue #42 not found"));
    })
    .await
    .expect("spawn blocking");
    shutdown.shutdown().await;
}

#[tokio::test]
async fn issue_neutralizes_controls_in_title_and_body() {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let controls = "a\u{1b}\u{7}\u{9b}\r\u{202e}b";
    let response = json!({"data":{"repository":{"issue":{"title":controls,"body":format!("{controls}\r\n\r\n**日本語** 🎉\n\nalpha\tbeta\n\n`Vec<T>`")}}}});
    set_sequential_responder(&handler, vec![response.to_string()]);
    let output = tokio::task::spawn_blocking(move || {
        vk_cmd(addr)
            .args(["issue", "https://github.com/owner/repository/issues/42"])
            .output()
    })
    .await;
    shutdown.shutdown().await;
    let output = output.expect("join vk").expect("run vk");
    assert!(output.status.success(), "issue display failed: {output:?}");
    let text = String::from_utf8(output.stdout).expect("UTF-8 output");
    assert!(
        text.contains("\x1b[1m日本語\x1b[0m"),
        "issue body Markdown bold styling must survive filtering: {text:?}"
    );
    assert_eq!(
        text.matches('�').count(),
        10,
        "CRLF must not add replacement characters: {text:?}"
    );
    for expected in ["日本語", "🎉", "alpha\tbeta", "Vec<T>"] {
        assert!(text.contains(expected), "missing {expected} in {text:?}");
    }
    assert_eq!(
        text.matches("a�����b").count(),
        2,
        "expected sanitized title and body: {text:?}"
    );
}
