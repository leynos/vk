//! The result document for a completed observation.
//!
//! A result exists only for a verified verdict. Its counts describe the
//! complete internal collection; `check_items` is a bounded projection for
//! display and says when it was truncated.

use chrono::SecondsFormat;
use serde::Serialize;

use crate::watch::api::RequestCounts;
use crate::watch::diagnostic::SCHEMA_VERSION;
use crate::watch::reducer::Verdict;
use crate::watch::snapshot::{CheckRecord, CheckState, Counts, Snapshot};

/// Facts about the invocation that a result records as provenance.
pub(crate) struct Provenance<'a> {
    /// Canonical URL of the pull request.
    pub(crate) target_url: String,
    /// App ID or client ID used to authenticate.
    pub(crate) app_id: &'a str,
    /// Installation that issued the token.
    pub(crate) installation_id: u64,
    /// Requests issued by this invocation.
    pub(crate) requests: &'a RequestCounts,
    /// Maximum check items to include.
    pub(crate) limit: usize,
}

impl Verdict {
    /// Stable verdict name.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Satisfied => "satisfied",
            Self::Failed => "failed",
        }
    }

    /// Exit code for this verdict.
    pub(crate) const fn exit_code(self) -> u8 {
        match self {
            Self::Satisfied => 0,
            Self::Failed => 1,
        }
    }
}

/// Machine document written to stdout for a completed observation.
#[derive(Debug, Serialize)]
pub(crate) struct ResultDocument {
    /// Breaking-change counter for the watch documents.
    schema_version: &'static str,
    /// Document discriminator.
    kind: &'static str,
    /// Position in the progress stream, when the result ends one.
    #[serde(skip_serializing_if = "Option::is_none")]
    sequence: Option<u64>,
    /// What was observed.
    target: TargetSection,
    /// Selection policy; `all_observed` makes no claim about required checks
    /// that never reported.
    selection: &'static str,
    /// `satisfied` or `failed`.
    verdict: &'static str,
    /// Whether the internal collection was complete; always true here.
    evidence_complete: bool,
    /// When the verifying snapshot was read.
    observed_at: String,
    /// Tally over the complete collection.
    counts: CountsSection,
    /// Bounded projection of the checks.
    check_items: CheckItems,
    /// Transport actually used.
    transport: &'static str,
    /// Identity that read the evidence.
    auth: AuthSection,
    /// Requests this invocation issued.
    requests: RequestsSection,
    /// Process exit code.
    exit_code: u8,
}

/// The observed target and revision.
#[derive(Debug, Serialize)]
struct TargetSection {
    /// Target kind.
    #[serde(rename = "type")]
    kind: &'static str,
    /// Canonical URL.
    url: String,
    /// Head commit of the pull request.
    head_sha: String,
    /// Commit whose checks were evaluated.
    evaluated_sha: String,
    /// Branch the pull request targets.
    base_ref: String,
    /// Commit the base branch pointed at when the evidence was read.
    base_sha: String,
}

/// Tally of check states.
#[derive(Debug, Serialize)]
struct CountsSection {
    /// Satisfying checks.
    satisfied: usize,
    /// Failed checks.
    failed: usize,
    /// Checks still running.
    pending: usize,
    /// Checks with an unclassifiable conclusion.
    unknown: usize,
}

impl From<Counts> for CountsSection {
    fn from(counts: Counts) -> Self {
        Self {
            satisfied: counts.satisfied,
            failed: counts.failed,
            pending: counts.pending,
            unknown: counts.unknown,
        }
    }
}

/// Bounded list of checks.
#[derive(Debug, Serialize)]
struct CheckItems {
    /// Checks in the complete collection.
    total: usize,
    /// Checks included in `items`.
    returned: usize,
    /// Whether `items` omits some checks.
    truncated: bool,
    /// Failed checks first, then the rest in GitHub's order.
    items: Vec<CheckItem>,
}

/// One displayed check.
#[derive(Debug, Serialize)]
struct CheckItem {
    /// Check-run name or status context.
    name: String,
    /// `check_run` or `status`.
    kind: &'static str,
    /// Classified state.
    state: &'static str,
    /// Link to details.
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// Owning app.
    #[serde(skip_serializing_if = "Option::is_none")]
    app: Option<String>,
}

/// The identity that read the evidence.
#[derive(Debug, Serialize)]
struct AuthSection {
    /// Always an App installation.
    kind: &'static str,
    /// App ID or client ID.
    app_id: String,
    /// Installation ID, as a string because it is an opaque identifier.
    installation_id: String,
}

/// Requests issued by the invocation.
#[derive(Debug, Serialize)]
struct RequestsSection {
    /// REST requests, including authentication.
    rest: u32,
    /// GraphQL requests.
    graphql: u32,
    /// GraphQL points charged.
    graphql_points: u32,
    /// Event-stream reconnects.
    reconnects: u32,
}

/// Order checks for display: failures first, otherwise GitHub's order.
pub(crate) fn display_order(checks: &[CheckRecord]) -> impl Iterator<Item = &CheckRecord> {
    let is_failure = |check: &&CheckRecord| check.state == CheckState::Failure;
    checks
        .iter()
        .filter(is_failure)
        .chain(checks.iter().filter(move |check| !is_failure(check)))
}

impl ResultDocument {
    /// Mark the document as record `sequence` of a progress stream.
    pub(crate) const fn in_stream(mut self, sequence: u64) -> Self {
        self.sequence = Some(sequence);
        self
    }

    /// Build the document for a verified verdict.
    pub(crate) fn new(verdict: Verdict, snapshot: &Snapshot, provenance: &Provenance<'_>) -> Self {
        let items: Vec<CheckItem> = display_order(&snapshot.checks)
            .take(provenance.limit)
            .map(|check| CheckItem {
                name: check.name.clone(),
                kind: check.kind.as_str(),
                state: check.state.as_str(),
                url: check.url.clone(),
                app: check.app.clone(),
            })
            .collect();
        Self {
            schema_version: SCHEMA_VERSION,
            kind: "vk.watch.result",
            sequence: None,
            target: TargetSection {
                kind: "pull_request",
                url: provenance.target_url.clone(),
                head_sha: snapshot.head_sha.clone(),
                evaluated_sha: snapshot.head_sha.clone(),
                base_ref: snapshot.base.ref_name.clone(),
                base_sha: snapshot.base.sha.clone(),
            },
            selection: "all_observed",
            verdict: verdict.as_str(),
            evidence_complete: true,
            observed_at: snapshot
                .observed_at
                .to_rfc3339_opts(SecondsFormat::Secs, true),
            counts: Counts::of(&snapshot.checks).into(),
            check_items: CheckItems {
                total: snapshot.checks.len(),
                returned: items.len(),
                truncated: items.len() < snapshot.checks.len(),
                items,
            },
            transport: "poll",
            auth: AuthSection {
                kind: "app_installation",
                app_id: provenance.app_id.to_owned(),
                installation_id: provenance.installation_id.to_string(),
            },
            requests: RequestsSection {
                rest: provenance.requests.rest(),
                graphql: provenance.requests.graphql(),
                graphql_points: provenance.requests.graphql_points(),
                reconnects: 0,
            },
            exit_code: verdict.exit_code(),
        }
    }
}
