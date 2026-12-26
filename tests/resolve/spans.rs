//! Request span parentage across lookup, reply and resolution.

/// Confirms each request warning retains the resolve command's parent span.
#[tokio::test]
async fn resolve_request_spans_are_children_of_resolve_comment() {
    let (calls, stdout, stderr, status) = super::run_script(
        hyper::StatusCode::NOT_FOUND,
        "",
        Vec::new(),
        Some("debug"),
        r#"{"data":{"resolveReviewThread":{"clientMutationId":null}}}"#,
        true,
    )
    .await;
    let stdout = String::from_utf8_lossy(&stdout);
    let stderr = String::from_utf8_lossy(&stderr);

    assert!(status.success(), "status: {status:?}, stderr: {stderr}");
    assert!(stdout.is_empty(), "unexpected stdout: {stdout}");
    for request_span in ["post_reply", "thread_lookup", "resolve_thread"] {
        let scoped_warning = format!("}}:{request_span}:");
        assert!(
            stderr.contains(&scoped_warning),
            "expected the resolve_comment parent before {scoped_warning}; stderr: {stderr}"
        );
    }
    assert_eq!(
        calls,
        [
            "POST /graphql",
            "POST /graphql",
            "POST /repos/o/r/pulls/83/comments/1/replies",
            "POST /graphql",
            "POST /graphql",
        ],
        "the stub must drive a reply and transient retries for both GraphQL requests"
    );
}
