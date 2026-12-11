//! GraphQL response fixtures shared by watch tests.

use serde_json::{Value, json};

/// Head commit used by most cases.
pub(crate) const HEAD: &str = "1111111111111111111111111111111111111111";
/// A different commit.
pub(crate) const OTHER: &str = "2222222222222222222222222222222222222222";

/// A check-run node.
pub(crate) fn check_run(name: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "__typename": "CheckRun",
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "detailsUrl": format!("https://ci.example/{name}"),
        "checkSuite": { "app": { "slug": "actions" } }
    })
}

/// One response page for a pull request at `head` whose last commit is
/// `commit`, with `nodes` and an optional next cursor.
pub(crate) fn page(head: &str, commit: &str, nodes: &Value, next: Option<&str>) -> Value {
    json!({ "data": {
        "repository": { "pullRequest": {
            "state": "OPEN",
            "headRefOid": head,
            "commits": { "nodes": [ { "commit": {
                "oid": commit,
                "statusCheckRollup": { "contexts": {
                    "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
                    "nodes": nodes
                } }
            } } ] }
        } },
        "rateLimit": { "cost": 1, "remaining": 4999 }
    } })
}
