//! The result document for a completed observation.
//!
//! A result exists only for a verified verdict. Its counts describe the
//! complete internal collection; `check_items` is a bounded projection for
//! display and says when it was truncated.

use chrono::SecondsFormat;
use serde::Serialize;

use crate::watch::api::RequestCounts;
use crate::watch::diagnostic::SCHEMA_VERSION;
use crate::watch::reducer::{Transport, Verdict};
use crate::watch::snapshot::{CheckRecord, CheckState, Counts, Snapshot};
use crate::watch::target::Target;

/// Facts about the invocation that a result records as provenance.
pub(crate) struct Provenance<'a> {
    /// What was observed.
    pub(crate) target: &'a Target,
    /// App ID or client ID used to authenticate.
    pub(crate) app_id: &'a str,
    /// Installation that issued the token.
    pub(crate) installation_id: u64,
    /// Requests issued by this invocation.
    pub(crate) requests: &'a RequestCounts,
    /// Maximum check items to include.
    pub(crate) limit: usize,
    /// Transport in use when the verdict was reached.
    pub(crate) transport: Transport,
    /// Times the event stream was attached again after its first attachment.
    pub(crate) reconnects: u32,
    /// Whether the verdict is over the required checks only.
    pub(crate) is_required: bool,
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
    /// Selection policy of a pull request watch: `required`, or
    /// `all_observed`, which makes no claim about required checks that
    /// never reported. A workflow run has
    /// no selection: its verdict is the run's own conclusion.
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<&'static str>,
    /// Present, and true, when the required checks were all established:
    /// from rulesets and from classic branch protection, read again for
    /// the verifying snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    requirements_complete: Option<bool>,
    /// `satisfied` or `failed`.
    verdict: &'static str,
    /// Whether the internal collection was complete; always true here.
    evidence_complete: bool,
    /// When the verifying snapshot was read.
    observed_at: String,
    /// Tally over the complete collection.
    counts: CountsSection,
    /// Bounded projection of the checks, or of a workflow run's jobs.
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
#[serde(tag = "type", rename_all = "snake_case")]
enum TargetSection {
    /// A pull request revision.
    PullRequest {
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
        /// `open`, `closed`, or `merged`. A verdict describes the checks
        /// of the revision, whatever became of the pull request.
        state: &'static str,
    },
    /// One attempt of a workflow run.
    WorkflowRun {
        /// Canonical URL of the run.
        url: String,
        /// Run ID, as a string because it is an opaque identifier.
        run_id: String,
        /// Attempt whose conclusion is the verdict.
        attempt: Option<u64>,
        /// Classified state of the run itself. The verdict follows this,
        /// not the tally of jobs: a job that is allowed to fail does not
        /// fail its run.
        #[serde(skip_serializing_if = "Option::is_none")]
        state: Option<&'static str>,
        /// Commit the run was started for.
        head_sha: String,
    },
}

impl TargetSection {
    /// Describe `target` as `snapshot` found it.
    fn new(target: &Target, snapshot: &Snapshot) -> Self {
        let url = target.url();
        let head_sha = snapshot.head_sha.clone();
        match target {
            Target::PullRequest(_) => Self::PullRequest {
                url,
                evaluated_sha: head_sha.clone(),
                head_sha,
                base_ref: snapshot.base.ref_name.clone(),
                base_sha: snapshot.base.sha.clone(),
                state: snapshot.pr_state.as_str(),
            },
            Target::Run(run) => Self::WorkflowRun {
                url,
                run_id: run.run_id.to_string(),
                attempt: snapshot.attempt,
                state: snapshot.checks.first().map(|run| run.state.as_str()),
                head_sha,
            },
        }
    }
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
    /// How many of the failed checks the pull request needs to merge, by
    /// GitHub's marking. Absent for a workflow run, and when a failed check
    /// carries no marking.
    #[serde(skip_serializing_if = "Option::is_none")]
    failed_required: Option<usize>,
}

impl From<Counts> for CountsSection {
    fn from(counts: Counts) -> Self {
        Self {
            satisfied: counts.satisfied,
            failed: counts.failed,
            pending: counts.pending,
            unknown: counts.unknown,
            failed_required: None,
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
    /// `check_run`, `status`, or `job`.
    kind: &'static str,
    /// Classified state.
    state: &'static str,
    /// Link to details.
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// Owning app.
    #[serde(skip_serializing_if = "Option::is_none")]
    app: Option<String>,
    /// Whether the pull request needs this check to merge, where known.
    #[serde(skip_serializing_if = "Option::is_none")]
    required: Option<bool>,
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

/// How many failed `checks` the pull request needs to merge, or `None` when
/// a failed check does not say.
///
/// The count is of checks that reported. It says nothing of a required check
/// that never did, which only `--required` can establish.
///
/// # Examples
///
/// An empty check list has no failed required checks.
pub(crate) fn failed_required(checks: &[CheckRecord]) -> Option<usize> {
    checks
        .iter()
        .filter(|check| check.state == CheckState::Failure)
        .try_fold(0, |count, check| {
            check
                .is_required
                .map(|is_required| count + usize::from(is_required))
        })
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
        let reported = snapshot.reported();
        let items: Vec<CheckItem> = display_order(reported)
            .take(provenance.limit)
            .map(|check| CheckItem {
                name: check.name.clone(),
                kind: check.kind.as_str(),
                state: check.state.as_str(),
                url: check.url.clone(),
                app: check.app.clone(),
                required: check.is_required,
            })
            .collect();
        Self {
            schema_version: SCHEMA_VERSION,
            kind: "vk.watch.result",
            sequence: None,
            target: TargetSection::new(provenance.target, snapshot),
            selection: match (provenance.target, provenance.is_required) {
                (Target::PullRequest(_), true) => Some("required"),
                (Target::PullRequest(_), false) => Some("all_observed"),
                (Target::Run(_), _) => None,
            },
            requirements_complete: provenance.is_required.then_some(true),
            verdict: verdict.as_str(),
            evidence_complete: true,
            observed_at: snapshot
                .observed_at
                .to_rfc3339_opts(SecondsFormat::Secs, true),
            counts: CountsSection {
                failed_required: match provenance.target {
                    Target::PullRequest(_) => failed_required(reported),
                    Target::Run(_) => None,
                },
                ..Counts::of(reported).into()
            },
            check_items: CheckItems {
                total: reported.len(),
                returned: items.len(),
                truncated: items.len() < reported.len(),
                items,
            },
            transport: provenance.transport.as_str(),
            auth: AuthSection {
                kind: "app_installation",
                app_id: provenance.app_id.to_owned(),
                installation_id: provenance.installation_id.to_string(),
            },
            requests: RequestsSection {
                rest: provenance.requests.rest(),
                graphql: provenance.requests.graphql(),
                graphql_points: provenance.requests.graphql_points(),
                reconnects: provenance.reconnects,
            },
            exit_code: verdict.exit_code(),
        }
    }
}

#[cfg(test)]
mod tests {
    //! Examples for the displayed check counts.

    #[test]
    fn empty_check_list_has_a_known_zero_required_failures() {
        assert_eq!(
            super::failed_required(&[]),
            Some(0),
            "no reported failures means zero, not an unknown count"
        );
    }
}
