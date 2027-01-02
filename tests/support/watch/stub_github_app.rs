//! One-shot GraphQL response scripting for App command process tests.

use crate::stub_github::{PolicyScript, StubGitHub, lock};

impl StubGitHub {
    /// Queue one raw GraphQL response for a one-shot command.
    pub fn enqueue_graphql(&self, body: &serde_json::Value) {
        lock(&self.state).command_pages.push_back(body.to_string());
    }
}

impl PolicyScript {
    /// Refuse a token exchange asking for `permission`.
    pub fn withhold_permission(&mut self, permission: &str) {
        self.withheld_permissions.push(permission.to_owned());
    }
}
