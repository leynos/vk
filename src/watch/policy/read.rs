//! Read which checks a branch requires.
//!
//! Two mechanisms can require checks, and a repository may use both:
//! rulesets, read with the Metadata permission, and classic branch
//! protection, read with the Administration permission. The set is whole
//! only when both were read, so a refusal of either is a failure, never an
//! empty policy.

use http::{Response, StatusCode};
use hyper::body::Bytes;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::Requirement;
use crate::watch::api::{ApiClient, Secret};
use crate::watch::http::HttpPort;
use crate::watch::reducer::{FetchFailure, PolicyLoss};
use crate::watch::snapshot::answered;
use crate::watch::target::PullRequestTarget;

/// Rules asked for in one request, the most GitHub returns.
const RULES_PER_PAGE: usize = 100;
/// Most pages of rules read for one branch.
const MAX_RULE_PAGES: usize = 10;
/// The rule type that names required checks.
const REQUIRED_STATUS_CHECKS: &str = "required_status_checks";
/// What GitHub says, with `404`, when classic protection requires no checks.
/// Any other `404` means the answer was withheld.
const NOT_REQUIRED: [&str; 2] = ["Branch not protected", "Required status checks not enabled"];

/// One rule that applies to a branch.
#[derive(Debug, Deserialize)]
struct Rule {
    /// What the rule governs.
    #[serde(rename = "type")]
    kind: String,
    /// Its settings, whose shape depends on the type.
    #[serde(default)]
    parameters: serde_json::Value,
}

/// Settings of a rule, as far as required checks need them.
#[derive(Debug, Deserialize)]
struct RuleParameters {
    /// Checks a `required_status_checks` rule names; absent from a reply
    /// this program cannot read as a list of checks.
    #[serde(default)]
    required_status_checks: Option<Vec<RuleCheck>>,
}

/// One check a ruleset requires.
#[derive(Debug, Deserialize)]
struct RuleCheck {
    /// Check-run name or status context.
    context: String,
    /// App that must report it.
    #[serde(default)]
    integration_id: Option<i64>,
}

/// Required checks of classic branch protection.
#[derive(Debug, Deserialize)]
struct Protection {
    /// Required names, without bindings; the older form of `checks`.
    #[serde(default)]
    contexts: Option<Vec<String>>,
    /// Required names with the app each is bound to.
    #[serde(default)]
    checks: Option<Vec<ProtectionCheck>>,
}

/// One check classic branch protection requires.
#[derive(Debug, Deserialize)]
struct ProtectionCheck {
    /// Check-run name or status context.
    context: String,
    /// App that must report it; absent or `-1` for any.
    #[serde(default)]
    app_id: Option<i64>,
}

/// An error reply.
#[derive(Debug, Deserialize)]
struct Refusal {
    /// What GitHub says went wrong.
    #[serde(default)]
    message: String,
}

/// The app a requirement is bound to, when the policy names a real one.
fn binding(id: Option<i64>) -> Option<u64> {
    id.and_then(|id| u64::try_from(id).ok())
        .filter(|id| *id > 0)
}

impl Rule {
    /// The requirements this rule adds.
    fn requirements(self) -> Result<Vec<Requirement>, FetchFailure> {
        match self.kind.as_str() {
            REQUIRED_STATUS_CHECKS => {
                let parameters: RuleParameters =
                    serde_json::from_value(self.parameters).map_err(|_| FetchFailure::Protocol)?;
                let checks = parameters
                    .required_status_checks
                    .ok_or(FetchFailure::Protocol)?;
                Ok(checks
                    .into_iter()
                    .map(|check| Requirement {
                        context: check.context,
                        app_id: binding(check.integration_id),
                    })
                    .collect())
            }
            // These policies gate other aspects of merging without naming checks.
            "branch_name_pattern"
            | "committer_email_pattern"
            | "commit_author_email_pattern"
            | "commit_message_pattern"
            | "copilot_code_review"
            | "creation"
            | "deletion"
            | "file_extension_restriction"
            | "file_path_restriction"
            | "lock_branch"
            | "max_file_path_length"
            | "max_file_size"
            | "max_ref_updates"
            | "merge_queue"
            | "merge_queue_locked_ref"
            | "non_fast_forward"
            | "pull_request"
            | "required_deployments"
            | "required_linear_history"
            | "required_review_thread_resolution"
            | "required_signatures"
            | "tag_name_pattern"
            | "update" => Ok(Vec::new()),
            kind => {
                // Only bounded rule identifiers may enter the diagnostic.
                let identifier_byte = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
                let name = if (1..=64).contains(&kind.len()) && kind.bytes().all(identifier_byte) {
                    kind
                } else {
                    "unrecognized"
                };
                Err(FetchFailure::Requirements(PolicyLoss::UnsupportedRule(
                    name.into(),
                )))
            }
        }
    }
}

impl Protection {
    /// The requirements classic protection adds.
    ///
    /// A reply that carries neither list says nothing about what is
    /// required, which is not the same as requiring nothing.
    fn requirements(self) -> Result<Vec<Requirement>, FetchFailure> {
        let unbound = |context| Requirement {
            context,
            app_id: None,
        };
        match (self.checks, self.contexts) {
            (Some(checks), _) => Ok(checks
                .into_iter()
                .map(|check| Requirement {
                    context: check.context,
                    app_id: binding(check.app_id),
                })
                .collect()),
            (None, Some(contexts)) => Ok(contexts.into_iter().map(unbound).collect()),
            (None, None) => Err(FetchFailure::Protocol),
        }
    }
}

/// The path segments naming `branch`, or `None` when the name could not be
/// a branch.
///
/// The name comes from a reply, and a reply must not be able to aim a
/// request with a credential at another resource: a name with an empty or
/// dot segment is refused, and every other character is percent-encoded.
fn branch_path(branch: &str) -> Option<String> {
    let is_plain = |segment: &&str| !matches!(*segment, "" | "." | "..");
    let segments: Vec<&str> = branch.split('/').collect();
    if !segments.iter().all(is_plain) {
        return None;
    }
    let encoded: Vec<String> = segments
        .iter()
        .map(|segment| url::form_urlencoded::byte_serialize(segment.as_bytes()).collect())
        .collect();
    Some(encoded.join("/"))
}

/// Decode the body of `response`.
fn decode<T: DeserializeOwned>(response: &Response<Bytes>) -> Result<T, FetchFailure> {
    serde_json::from_slice(response.body()).map_err(|_| FetchFailure::Protocol)
}

/// How a reply that is not a success fails a policy read.
fn refused(status: StatusCode, loss: PolicyLoss) -> FetchFailure {
    match status {
        StatusCode::UNAUTHORIZED => FetchFailure::AccessDenied,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => FetchFailure::Requirements(loss),
        _ => FetchFailure::Protocol,
    }
}

/// Whether a `404` says that classic protection requires no checks.
fn says_nothing_is_required(response: &Response<Bytes>) -> bool {
    response.status() == StatusCode::NOT_FOUND
        && decode::<Refusal>(response)
            .is_ok_and(|refusal| NOT_REQUIRED.contains(&refusal.message.as_str()))
}

/// Reads the policy of one branch.
struct Reader<'a, H> {
    /// Authenticated request builder.
    api: &'a ApiClient<'a, H>,
    /// Installation token.
    token: &'a Secret,
    /// `/repos/{owner}/{repo}`.
    repository: String,
    /// The branch, as path segments.
    branch: String,
}

impl<H: HttpPort> Reader<'_, H> {
    /// Read one page of the rules that apply to the branch.
    async fn rules_page(&self, page: usize) -> Result<Vec<Rule>, FetchFailure> {
        let path = format!(
            "{}/rules/branches/{}?per_page={RULES_PER_PAGE}&page={page}",
            self.repository, self.branch
        );
        let reply = self.api.get(&path, self.token).await;
        let response = answered(reply)?;
        match response.status() {
            StatusCode::OK => decode(&response),
            status => Err(refused(status, PolicyLoss::RulesInaccessible)),
        }
    }

    /// Read what rulesets require.
    async fn rules(&self) -> Result<Vec<Requirement>, FetchFailure> {
        let mut requirements = Vec::new();
        for page in 1..=MAX_RULE_PAGES {
            let rules = self.rules_page(page).await?;
            let is_last_page = rules.len() < RULES_PER_PAGE;
            for rule in rules {
                requirements.extend(rule.requirements()?);
            }
            if is_last_page {
                return Ok(requirements);
            }
        }
        Err(FetchFailure::Requirements(PolicyLoss::TooManyRules))
    }

    /// Read what classic branch protection requires.
    async fn protection(&self) -> Result<Vec<Requirement>, FetchFailure> {
        let path = format!(
            "{}/branches/{}/protection/required_status_checks",
            self.repository, self.branch
        );
        let reply = self.api.get(&path, self.token).await;
        let response = answered(reply)?;
        if says_nothing_is_required(&response) {
            return Ok(Vec::new());
        }
        match response.status() {
            StatusCode::OK => decode::<Protection>(&response)?.requirements(),
            status => Err(refused(status, PolicyLoss::ProtectionInaccessible)),
        }
    }
}

/// Read every check `branch` of the target's repository requires.
///
/// The result is sorted and holds each requirement once. An empty result
/// means that both mechanisms were read and neither requires a check.
///
/// # Errors
///
/// Returns [`FetchFailure::Requirements`] when either mechanism cannot be
/// read or holds a rule that cannot be mapped to check names, and the
/// failure of the request otherwise.
///
/// # Examples
///
/// ```ignore
/// let requirements = read(&api, &token, &target, "main").await?;
/// ```
pub(crate) async fn read<H: HttpPort>(
    api: &ApiClient<'_, H>,
    token: &Secret,
    target: &PullRequestTarget,
    branch: &str,
) -> Result<Vec<Requirement>, FetchFailure> {
    let reader = Reader {
        api,
        token,
        repository: format!("/repos/{}/{}", target.owner, target.repo),
        branch: branch_path(branch).ok_or(FetchFailure::Protocol)?,
    };
    let mut requirements = reader.rules().await?;
    requirements.extend(reader.protection().await?);
    requirements.sort();
    requirements.dedup();
    Ok(requirements)
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
