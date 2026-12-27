//! Script the GraphQL responses in the order the command should request them.

use serde_json::json;
use vk::test_utils::scripted_http::ScriptedReply;

/// A visible comment must trigger the follow-up review lookup.
fn review_thread() -> Vec<ScriptedReply> {
    let page = json!({"endCursor":null,"hasNextPage":false});
    let comment = json!({
        "body":"Please check the retry interval",
        "path":"src/retry.rs", "diffHunk":"@@ -1 +1 @@\n-old\n+new\n",
        "originalPosition":1, "position":1,
        "url":"https://github.com/o/r/pull/83#discussion_r1",
        "author":{"login":"octo"}
    });
    let thread = json!({
        "id":"thread", "isResolved":false, "isOutdated":false,
        "comments":{"nodes":[comment], "pageInfo":page}
    });
    let threads = json!({"nodes":[thread], "pageInfo":page});
    let data = json!({"data":{"repository":{"pullRequest":{"reviewThreads":threads}}}});
    vec![
        ScriptedReply::json(200, data.to_string()),
        ScriptedReply::json(200, include_str!("../fixtures/reviews_empty.json")),
    ]
}

pub(super) fn script(command: &str, kind: &str) -> Vec<ScriptedReply> {
    if (command, kind) == ("pr", "success") {
        return review_thread();
    }
    let page = json!({"endCursor":null,"hasNextPage":false});
    let comments = json!({"nodes":[{"fullDatabaseId":"1"}],"pageInfo":page});
    let nodes = if command == "resolve" {
        json!([{"id":"t","comments":comments}])
    } else {
        json!([])
    };
    let nodes = if kind == "missing" { json!([]) } else { nodes };
    let threads = json!({"nodes":nodes, "pageInfo":page});
    let repo = json!({"pullRequest":{"reviewThreads":threads},"issue":{"title":"Proof title","body":"Proof body"}});
    match kind {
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
