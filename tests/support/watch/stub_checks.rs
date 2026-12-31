//! GraphQL replies the GitHub stand-in gives for a pull request's checks.

use std::collections::VecDeque;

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
                "checkSuites": { "totalCount": 0, "nodes": [] },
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

/// Scripted GraphQL pages, each answered only to the cursor that leads to it,
/// so that a client which never follows a cursor cannot reach a later page.
#[derive(Default)]
pub struct Pages {
    /// Bodies in order, each with the cursor it must be asked for by; the
    /// last one repeats.
    queue: VecDeque<(Option<String>, String)>,
    /// Cursor the page queued last offers for the next one.
    offered: Option<String>,
}

impl Pages {
    /// Queue `body`, which offers `next_cursor` for the page after it.
    pub fn push(&mut self, body: String, next_cursor: Option<&str>) {
        let after = std::mem::replace(&mut self.offered, next_cursor.map(str::to_owned));
        self.queue.push_back((after, body));
    }

    /// The body for a request whose JSON `request` asks from its cursor, or a
    /// refusal when nothing is scripted or the cursor is not the one expected.
    pub fn answer(&mut self, request: &str) -> (u16, String) {
        let cursor = serde_json::from_str::<Value>(request)
            .ok()
            .and_then(|body| {
                body.pointer("/variables/cursor")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        let Some((after, _)) = self.queue.front() else {
            return (500, json!({ "message": "no page scripted" }).to_string());
        };
        if *after != cursor {
            return (
                400,
                json!({ "message": "unexpected cursor", "cursor": cursor }).to_string(),
            );
        }
        let page = if self.queue.len() > 1 {
            self.queue.pop_front()
        } else {
            self.queue.front().cloned()
        };
        page.map_or_else(|| (500, String::new()), |(_, body)| (200, body))
    }
}
