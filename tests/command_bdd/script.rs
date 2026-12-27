//! Script the GraphQL responses in the order the command should request them.

use serde_json::{Value, json};
use vk_test_support::scripted_http::ScriptedReply;

/// A complete first-page comment that can lead to another comment page.
fn review_comment() -> Value {
    json!({
        "body":"Please check the retry interval",
        "path":"src/retry.rs", "diffHunk":"@@ -1 +1 @@\n-old\n+new\n",
        "originalPosition":1, "position":1,
        "url":"https://github.com/o/r/pull/83#discussion_r1",
        "author":{"login":"octo"}
    })
}

/// A visible comment must trigger the follow-up review lookup.
fn review_thread() -> Vec<ScriptedReply> {
    let page = json!({"endCursor":null,"hasNextPage":false});
    let thread = json!({
        "id":"thread", "isResolved":false, "isOutdated":false,
        "comments":{"nodes":[review_comment()], "pageInfo":page}
    });
    let threads = json!({"nodes":[thread], "pageInfo":page});
    let data = json!({"data":{"repository":{"pullRequest":{"reviewThreads":threads}}}});
    vec![
        ScriptedReply::json(200, data.to_string()),
        ScriptedReply::json(200, include_str!("../fixtures/reviews_empty.json")),
    ]
}

/// The first comment page is valid, but its continuation is incomplete.
fn paged_comment_failure() -> Vec<ScriptedReply> {
    let first_page = json!({"endCursor":"next","hasNextPage":true});
    let last_page = json!({"endCursor":null,"hasNextPage":false});
    let thread = json!({
        "id":"thread", "isResolved":false, "isOutdated":false,
        "comments":{"nodes":[review_comment()], "pageInfo":first_page}
    });
    let threads = json!({"nodes":[thread],"pageInfo":last_page});
    vec![
        ScriptedReply::json(
            200,
            json!({"data":{"repository":{"pullRequest":{"reviewThreads":threads}}}}).to_string(),
        ),
        ScriptedReply::json(
            200,
            json!({"data":{"node":{"comments":{"nodes":null,"pageInfo":last_page}}}}).to_string(),
        ),
    ]
}

/// Build the comment connection for one command-level failure case.
fn comment_connection(kind: &str, page: &Value) -> Value {
    match kind {
        "null_comment_list" => json!({"nodes":null,"pageInfo":page}),
        "omitted_comment_list" => json!({"pageInfo":page}),
        "null_comment_entry" => json!({"nodes":[null],"pageInfo":page}),
        "null_comment_id" => json!({"nodes":[{"fullDatabaseId":null}],"pageInfo":page}),
        _ => json!({"nodes":[{"fullDatabaseId":"1"}],"pageInfo":page}),
    }
}

pub(super) fn script(command: &str, kind: &str) -> Vec<ScriptedReply> {
    if (command, kind) == ("pr", "success") {
        return review_thread();
    }
    if (command, kind) == ("pr", "paged_null_comment_list") {
        return paged_comment_failure();
    }
    let page = json!({"endCursor":null,"hasNextPage":false});
    let comments = comment_connection(kind, &page);
    let nodes = if command == "resolve" {
        json!([{"id":"t","comments":comments}])
    } else if matches!(
        kind,
        "null_comment_list" | "omitted_comment_list" | "null_comment_entry"
    ) {
        json!([{"id":"t","isResolved":false,"isOutdated":false,"comments":comments}])
    } else {
        json!([])
    };
    let nodes = if kind == "missing" { json!([]) } else { nodes };
    let threads = match kind {
        "null_nodes" => json!({"nodes":null,"pageInfo":page}),
        "null_entry" => json!({"nodes":[null],"pageInfo":page}),
        "omitted_nodes" => json!({"pageInfo":page}),
        _ => json!({"nodes":nodes, "pageInfo":page}),
    };
    let repo = json!({"pullRequest":{"reviewThreads":threads},"issue":{"title":"Proof title","body":"Proof body"}});
    match kind {
        "absent" => vec![ScriptedReply::json(
            200,
            r#"{"data":{"repository":{"issue":null}}}"#,
        )],
        "forbidden" => vec![ScriptedReply::json(403, r#"{"message":"Forbidden"}"#)],
        "unknown" => vec![ScriptedReply::json(404, r#"{"message":"Missing"}"#)],
        "mutation" => vec![
            ScriptedReply::json(200, json!({"data":{"repository":repo}}).to_string()),
            ScriptedReply::json(503, r#"{"message":"Unavailable"}"#),
        ],
        "api" => vec![ScriptedReply::json(
            200,
            r#"{"errors":[{"message":"fixture rejected the operation"}]}"#,
        )],
        "http" => vec![ScriptedReply::json(401, r#"{"message":"Unauthorized"}"#)],
        _ => vec![
            ScriptedReply::json(200, json!({"data":{"repository":repo}}).to_string()),
            ScriptedReply::json(
                200,
                r#"{"data":{"resolveReviewThread":{"clientMutationId":null}}}"#,
            ),
        ],
    }
}
