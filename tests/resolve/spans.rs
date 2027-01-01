//! Request span parentage across lookup, reply and resolution.
//!
//! This is a submodule of the `tests/resolve.rs` harness and uses its
//! `ScriptReplies` and `run_script`. It checks that the `post_reply`,
//! `thread_lookup` and `resolve_thread` warnings are logged in spans that are
//! children of `resolve_comment`.

/// Confirms each request warning retains the resolve command's parent span.
#[tokio::test]
async fn resolve_request_spans_are_children_of_resolve_comment() {
    let replies = super::ScriptReplies {
        rest_status: hyper::StatusCode::NOT_FOUND,
        mutation_response: r#"{"data":{"resolveReviewThread":{"clientMutationId":null}}}"#,
        retry_each_query: true,
    };
    let (calls, stdout, stderr, status) =
        super::run_script(replies, "", Vec::new(), Some("debug")).await;
    let stdout = String::from_utf8_lossy(&stdout);
    let stderr = String::from_utf8_lossy(&stderr);

    assert!(status.success(), "status: {status:?}, stderr: {stderr}");
    assert!(stdout.is_empty(), "unexpected stdout: {stdout}");
    for request_span in ["post_reply", "thread_lookup", "resolve_thread"] {
        let scoped_warning = format!(":{request_span}:");
        assert!(
            stderr
                .lines()
                .any(|line| line
                    .split_once("resolve_comment{")
                    .is_some_and(|(_, fields)| {
                        fields
                            .split_once('}')
                            .is_some_and(|(_, child)| child.starts_with(&scoped_warning))
                    })),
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
