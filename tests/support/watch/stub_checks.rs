//! GraphQL replies the GitHub stand-in gives for a pull request's checks.

use serde_json::{Value, json};

use super::STUB_BASE;

/// One check to report: name, status, and conclusion.
pub type Check<'a> = (&'a str, &'a str, Option<&'a str>);

/// One page of checks for a pull request at `head`, with a cursor when more
/// pages follow. A check is marked required when `is_required` says so.
pub fn page(
    head: &str,
    checks: &[Check<'_>],
    next_cursor: Option<&str>,
    is_required: &dyn Fn(&str) -> bool,
) -> String {
    let nodes: Vec<Value> = checks
        .iter()
        .map(|(name, status, conclusion)| {
            json!({
                "__typename": "CheckRun",
                "name": name,
                "status": status,
                "conclusion": conclusion,
                "isRequired": is_required(name),
                "detailsUrl": format!("https://ci.example/{name}"),
                "checkSuite": { "app": { "slug": "actions", "databaseId": 15368 } }
            })
        })
        .collect();
    json!({ "data": {
        "repository": { "pullRequest": {
            "state": "OPEN",
            "headRefOid": head,
            "baseRefName": "main",
            "baseRefOid": STUB_BASE,
            "commits": { "nodes": [ { "commit": {
                "oid": head,
                "statusCheckRollup": { "contexts": {
                    "pageInfo": {
                        "hasNextPage": next_cursor.is_some(),
                        "endCursor": next_cursor
                    },
                    "nodes": nodes
                } }
            } } ] }
        } },
        "rateLimit": { "cost": 1, "remaining": 4999 }
    } })
    .to_string()
}
