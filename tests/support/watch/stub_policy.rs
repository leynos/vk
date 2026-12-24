//! Branch policy the GitHub stand-in reports: rulesets and classic branch
//! protection, and whether the installation may read the latter.

use serde_json::{Value, json};

/// What GitHub says of a resource an installation may not read.
const NOT_ACCESSIBLE: &str = "Resource not accessible by integration";

/// The policy of the base branch. Unscripted, the branch requires nothing.
#[derive(Default)]
pub struct PolicyScript {
    /// Checks a ruleset requires.
    ruleset: Vec<String>,
    /// Checks classic branch protection requires.
    protection: Vec<String>,
    /// Whether the installation lacks the Administration permission.
    is_administration_withheld: bool,
    /// Repository permission names the installation refuses to grant.
    withheld_permissions: Vec<String>,
    /// Whether the protection endpoint hides its answer from any token.
    is_protection_refused: bool,
}

/// Which part of a branch's policy a read asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PolicyRead {
    /// The rules that apply to the branch, including rulesets.
    Rules,
    /// Classic branch protection's required status checks.
    Protection,
}

impl PolicyRead {
    /// Classify `path`, or return `None` when it reads no part of a policy.
    pub fn of(path: &str) -> Option<Self> {
        if path.contains("/rules/branches/") {
            Some(Self::Rules)
        } else if path.ends_with("/protection/required_status_checks") {
            Some(Self::Protection)
        } else {
            None
        }
    }
}

impl PolicyScript {
    /// Require `context` through a ruleset.
    pub fn require_by_ruleset(&mut self, context: &str) {
        self.ruleset.push(context.to_owned());
    }

    /// Require `context` through classic branch protection.
    pub fn require_by_protection(&mut self, context: &str) {
        self.protection.push(context.to_owned());
    }

    /// Whether either part of the policy requires `context`.
    pub fn requires(&self, context: &str) -> bool {
        self.ruleset
            .iter()
            .chain(&self.protection)
            .any(|required| required == context)
    }

    /// Install the App without the Administration permission.
    pub const fn withhold_administration(&mut self) {
        self.is_administration_withheld = true;
    }

    /// Refuse a token exchange asking for `permission`.
    #[allow(
        dead_code,
        reason = "shared support used by the App command process tests"
    )]
    pub fn withhold_permission(&mut self, permission: &str) {
        self.withheld_permissions.push(permission.to_owned());
    }

    /// Hide classic protection behind a `404`, whatever the token holds.
    pub const fn refuse_protection(&mut self) {
        self.is_protection_refused = true;
    }

    /// Whether a token with the permissions in `body` can be issued.
    pub fn grants(&self, body: &str) -> bool {
        let Some(permissions) = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|request| request.pointer("/permissions").cloned())
            .and_then(|permissions| permissions.as_object().cloned())
        else {
            return false;
        };
        let asks_for_administration = permissions.contains_key("administration");
        let asks_for_withheld = permissions
            .keys()
            .any(|name| self.withheld_permissions.contains(name));
        let is_refused =
            asks_for_withheld || (self.is_administration_withheld && asks_for_administration);
        !is_refused
    }

    /// Answer a read of `part` of the policy.
    pub fn answer(&self, part: PolicyRead) -> (u16, String) {
        if part == PolicyRead::Rules {
            return (200, self.rules().to_string());
        }
        if self.is_administration_withheld {
            return (403, json!({ "message": NOT_ACCESSIBLE }).to_string());
        }
        if self.is_protection_refused {
            // GitHub also hides what a token may not see behind a plain 404.
            return (404, json!({ "message": "Not Found" }).to_string());
        }
        if self.protection.is_empty() {
            return (
                404,
                json!({ "message": "Branch not protected" }).to_string(),
            );
        }
        let checks: Vec<Value> = self
            .protection
            .iter()
            .map(|context| json!({ "context": context, "app_id": null }))
            .collect();
        let reply = json!({ "strict": false, "contexts": self.protection, "checks": checks });
        (200, reply.to_string())
    }

    /// The rules that apply to the branch.
    fn rules(&self) -> Value {
        if self.ruleset.is_empty() {
            return json!([{ "type": "deletion", "ruleset_id": 1 }]);
        }
        let checks: Vec<Value> = self
            .ruleset
            .iter()
            .map(|context| json!({ "context": context }))
            .collect();
        json!([
            { "type": "deletion", "ruleset_id": 1 },
            { "type": "required_status_checks", "ruleset_id": 2, "parameters": {
                "strict_required_status_checks_policy": false,
                "required_status_checks": checks
            } }
        ])
    }
}
