//! The evidence model: what one read of a pull request established.
//!
//! A [`Snapshot`] binds a set of check records to the revision they belong
//! to and says explicitly whether the collection is complete. Verdict logic
//! consumes only this model, never a wire type.

use chrono::{DateTime, Utc};

/// Lifecycle state of the pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrState {
    /// Open for review.
    Open,
    /// Closed without merging.
    Closed,
    /// Merged.
    Merged,
}

impl PrState {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }
}

/// Which GitHub mechanism reported a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CheckKind {
    /// A check run, such as a GitHub Actions job.
    CheckRun,
    /// A legacy commit status context.
    Status,
    /// A workflow run, the evidence a run watch is decided on.
    WorkflowRun,
    /// A job of a workflow run, shown beside the run.
    Job,
    /// A required check that nothing has reported yet.
    Expected,
    /// A context GitHub listed but this program could not read or
    /// recognize; what it is called says nothing about what it is.
    Unreadable,
}

impl CheckKind {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::CheckRun => "check_run",
            Self::Status => "status",
            Self::WorkflowRun => "workflow_run",
            Self::Job => "job",
            Self::Expected => "expected",
            Self::Unreadable => "unreadable",
        }
    }
}

/// Classified state of one check.
///
/// `Neutral` and `Skipped` are kept apart from `Success` because GitHub
/// reports them separately, although all three satisfy a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckState {
    /// Not yet terminal.
    Pending,
    /// Completed successfully.
    Success,
    /// Completed with a neutral conclusion.
    Neutral,
    /// Skipped.
    Skipped,
    /// Completed without satisfying the check.
    Failure,
    /// Terminal, with a conclusion this program cannot classify.
    Unknown,
}

impl CheckState {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Success => "success",
            Self::Neutral => "neutral",
            Self::Skipped => "skipped",
            Self::Failure => "failure",
            Self::Unknown => "unknown",
        }
    }
}

/// One check run or commit status on the observed commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckRecord {
    /// Check-run name or status context.
    pub(crate) name: String,
    /// Reporting mechanism.
    pub(crate) kind: CheckKind,
    /// Classified state.
    pub(crate) state: CheckState,
    /// Link to the check's details, when GitHub supplied one.
    pub(crate) url: Option<String>,
    /// Slug of the app that owns a check run.
    pub(crate) app: Option<String>,
    /// Identifier of that app, which a required check can be bound to.
    pub(crate) app_id: Option<u64>,
    /// Whether the pull request needs this check to merge: GitHub's own
    /// marking, or the policy's under `--required`. `None` where nothing
    /// says, as for the jobs of a workflow run. The marking describes a
    /// check that reported; it cannot reveal a required one that did not.
    pub(crate) is_required: Option<bool>,
}

/// Why a collection cannot be trusted as the whole evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IncompleteReason {
    /// More records exist than the collection bound allows.
    CollectionLimit,
    /// The head commit or the collection changed between pages of one read.
    InconsistentRead,
    /// The rollup belongs to a commit other than the pull request head.
    StaleRollup,
    /// The test merge commit carries statuses of its own, which GitHub
    /// requires in place of the head's, and which this read does not judge.
    MergeCommitStatuses,
}

impl IncompleteReason {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::CollectionLimit => "collection_limit",
            Self::InconsistentRead => "inconsistent_read",
            Self::StaleRollup => "stale_rollup",
            Self::MergeCommitStatuses => "merge_commit_statuses",
        }
    }

    /// Whether a later read could plausibly be complete.
    pub(crate) const fn is_transient(self) -> bool {
        match self {
            Self::CollectionLimit | Self::MergeCommitStatuses => false,
            Self::InconsistentRead | Self::StaleRollup => true,
        }
    }
}

/// Whether a snapshot holds the whole evidence for its revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Completeness {
    /// Every page was read and belongs to one revision.
    Complete,
    /// The collection is partial; it can never support a verdict.
    Incomplete(IncompleteReason),
}

/// The branch a pull request targets, and the commit that branch pointed at.
///
/// A pull request can be retargeted, and its base branch can move, without
/// the head changing. Either is a change of what the pull request would
/// merge into, so a verdict must not straddle it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Base {
    /// Name of the base branch.
    pub(crate) ref_name: String,
    /// Full SHA the base branch pointed at.
    pub(crate) sha: String,
}

/// One check a branch requires.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Requirement {
    /// Check-run name or status context that must report.
    pub(crate) context: String,
    /// The app that must report it, when the policy names one.
    pub(crate) app_id: Option<u64>,
}

/// Evidence determines both the verdict input and the displayed records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Evidence {
    /// A pull request is judged by the checks that are shown.
    PullRequest(Vec<CheckRecord>),
    /// GitHub decides the verdict. A job can fail without failing the run.
    Run(RunEvidence),
}

/// One run and its display-only jobs, with record roles checked at creation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunEvidence {
    /// Attempt that supplied the jobs.
    attempt: u64,
    /// Authoritative workflow-run verdict.
    run: Box<CheckRecord>,
    /// Display-only job details.
    jobs: Vec<CheckRecord>,
}

/// A record was given the wrong role in run evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum RunEvidenceError {
    /// The verdict record must describe the workflow run.
    #[error("the verdict record is not a workflow run")]
    WrongRunKind,
    /// Only job records belong in the displayed job list.
    #[error("the job list contains a record that is not a job")]
    WrongJobKind,
}

impl Evidence {
    /// Build run evidence only when its verdict and display records agree.
    pub(crate) fn run(
        attempt: u64,
        run: CheckRecord,
        jobs: Vec<CheckRecord>,
    ) -> Result<Self, RunEvidenceError> {
        if run.kind != CheckKind::WorkflowRun {
            return Err(RunEvidenceError::WrongRunKind);
        }
        if jobs.iter().any(|job| job.kind != CheckKind::Job) {
            return Err(RunEvidenceError::WrongJobKind);
        }
        Ok(Self::Run(RunEvidence {
            attempt,
            run: Box::new(run),
            jobs,
        }))
    }
}

/// One complete or explicitly partial read of a watch target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    /// Full SHA of the commit the evidence belongs to: the pull request head
    /// when the read began, or the commit a run was started for.
    pub(crate) head_sha: String,
    /// What the pull request would merge into when the read began.
    pub(crate) base: Base,
    /// Lifecycle state of the pull request.
    pub(crate) pr_state: PrState,
    /// The evidence a verdict is decided on.
    pub(crate) evidence: Evidence,
    /// The requirements `checks` was selected by, sorted; `None` when every
    /// check observed is judged. Two reads under different requirements are
    /// not reads of the same subject, even if they select the same checks.
    pub(crate) requirements: Option<Vec<Requirement>>,
    /// Whether `checks` is the whole evidence.
    pub(crate) completeness: Completeness,
    /// When the read finished.
    pub(crate) observed_at: DateTime<Utc>,
}

impl Snapshot {
    /// Evaluate the run itself even when it has no jobs.
    pub(crate) fn checks(&self) -> &[CheckRecord] {
        match &self.evidence {
            Evidence::PullRequest(checks) => checks,
            Evidence::Run(run) => std::slice::from_ref(run.run.as_ref()),
        }
    }
    /// Show jobs for a run and checks for a pull request.
    pub(crate) fn reported(&self) -> &[CheckRecord] {
        match &self.evidence {
            Evidence::PullRequest(checks) => checks,
            Evidence::Run(run) => &run.jobs,
        }
    }
    /// A pull request has no attempt number.
    pub(crate) fn attempt(&self) -> Option<u64> {
        match &self.evidence {
            Evidence::Run(run) => Some(run.attempt),
            Evidence::PullRequest(_) => None,
        }
    }
    /// A run always has one verdict record.
    pub(crate) fn run_state(&self) -> Option<CheckState> {
        match &self.evidence {
            Evidence::Run(run) => Some(run.run.state),
            Evidence::PullRequest(_) => None,
        }
    }
}

/// Tally of check states in one snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub(crate) struct Counts {
    /// Checks that satisfy: success, neutral, or skipped.
    pub(crate) satisfied: usize,
    /// Checks that completed without satisfying.
    pub(crate) failed: usize,
    /// Checks not yet terminal.
    pub(crate) pending: usize,
    /// Terminal checks with an unclassifiable conclusion.
    pub(crate) unknown: usize,
}

impl Counts {
    /// Tally `checks`.
    pub(crate) fn of(checks: &[CheckRecord]) -> Self {
        checks.iter().fold(Self::default(), |mut counts, check| {
            match check.state {
                CheckState::Success | CheckState::Neutral | CheckState::Skipped => {
                    counts.satisfied += 1;
                }
                CheckState::Failure => counts.failed += 1,
                CheckState::Pending => counts.pending += 1,
                CheckState::Unknown => counts.unknown += 1,
            }
            counts
        })
    }

    /// Total number of checks tallied.
    pub(crate) const fn total(&self) -> usize {
        self.satisfied + self.failed + self.pending + self.unknown
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
