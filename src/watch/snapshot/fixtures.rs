//! GraphQL response fixtures shared by watch tests.

use serde_json::{Value, json};

/// Head commit used by most cases.
pub(crate) const HEAD: &str = "1111111111111111111111111111111111111111";
/// A different commit.
pub(crate) const OTHER: &str = "2222222222222222222222222222222222222222";
/// Commit the base branch points at.
pub(crate) const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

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
            "baseRefName": "main",
            "baseRefOid": BASE,
            "commits": { "nodes": [ { "commit": {
                "oid": commit,
                "checkSuites": { "totalCount": 0, "nodes": [] },
                "statusCheckRollup": { "contexts": {
                    "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
                    "nodes": nodes
                } }
            } } ] }
        } },
        "rateLimit": { "cost": 1, "remaining": 4999 }
    } })
}
