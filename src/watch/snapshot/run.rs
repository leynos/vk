//! Read a snapshot of one workflow run through the REST API.
//!
//! The run itself is the evidence a verdict rests on: GitHub decides whether
//! a run passed, including for jobs that are allowed to fail. The jobs of the
//! run's current attempt are read alongside for display, when the run has
//! changed or they are old. Each request is counted, and the job collection
//! is bounded like any other.

use std::cell::RefCell;
use std::time::Duration;

use http::Response;
use hyper::body::Bytes;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::classify::rest_state;
use super::model::{
    Base, CheckKind, CheckRecord, Completeness, IncompleteReason, PrState, Snapshot,
};
use super::response::usable;
use super::tokens::Tokens;
use super::{MAX_RECORDS, SnapshotSource};
use crate::github_app::api::{ApiClient, ApiError, Secret};
use crate::github_app::auth::TokenProvider;
use crate::github_app::clock::Clock;
use crate::github_app::http::HttpPort;
use crate::watch::plan::CommitSha;
use crate::watch::reducer::FetchFailure;
use crate::watch::target::RunTarget;

/// Longest time the jobs of an unchanged run are shown without reading them
/// again: the scheduled reconciliation of an otherwise unchanged tick.
const JOBS_MAX_AGE: Duration = Duration::from_secs(300);

/// Jobs requested per page; the most GitHub returns.
const JOBS_PER_PAGE: usize = 100;
/// Name shown for a run whose workflow GitHub did not name.
const UNNAMED_RUN: &str = "(workflow run)";

/// A workflow run, as far as watch reads it.
#[derive(Debug, Deserialize)]
struct RunReply {
    /// Attempt the run is currently on, counting from one.
    run_attempt: u64,
    /// Lifecycle status, such as `in_progress` or `completed`.
    status: Option<String>,
    /// Conclusion, once completed.
    conclusion: Option<String>,
    /// Commit the run was started for.
    head_sha: String,
    /// Workflow name.
    name: Option<String>,
    /// Page describing the run.
    html_url: Option<String>,
}

/// One page of a run attempt's jobs.
#[derive(Debug, Deserialize)]
struct JobsReply {
    /// Jobs in the whole collection.
    total_count: usize,
    /// Jobs on this page.
    #[serde(default)]
    jobs: Vec<JobReply>,
}

/// One job of a run attempt.
#[derive(Debug, Deserialize)]
struct JobReply {
    /// Job name.
    name: String,
    /// Lifecycle status.
    status: Option<String>,
    /// Conclusion, once completed.
    conclusion: Option<String>,
    /// Page describing the job.
    html_url: Option<String>,
}

/// What a run looked like, as far as its jobs could have changed with it.
type RunIdentity = (u64, Option<String>, Option<String>, CommitSha);

/// The jobs last read in full, and for which run.
struct KnownJobs {
    /// The run they were read with.
    run: RunIdentity,
    /// The jobs.
    jobs: Vec<CheckRecord>,
    /// Monotonic time of the read.
    read_at: Duration,
}

/// Reads snapshots of one workflow run through REST.
///
/// The jobs are for display, so an unchanged tick reads the run alone and
/// shows the jobs it last read, as the design's request budget asks; they are
/// read again when the run changes and at least every [`JOBS_MAX_AGE`].
pub(crate) struct RunSnapshots<'a, H, C, P> {
    /// Run to read.
    pub(crate) target: &'a RunTarget,
    /// Authenticated request builder.
    pub(crate) api: ApiClient<'a, H>,
    /// Time source.
    pub(crate) clock: &'a C,
    /// Installation token, renewed before it expires.
    pub(crate) tokens: &'a Tokens<'a, C, P>,
    /// The jobs last read in full.
    known: RefCell<Option<KnownJobs>>,
}

impl<'a, H: HttpPort, C: Clock, P: TokenProvider> RunSnapshots<'a, H, C, P> {
    /// A reader of `target` that has read nothing yet.
    pub(crate) const fn new(
        target: &'a RunTarget,
        api: ApiClient<'a, H>,
        clock: &'a C,
        tokens: &'a Tokens<'a, C, P>,
    ) -> Self {
        Self {
            target,
            api,
            clock,
            tokens,
            known: RefCell::new(None),
        }
    }

    /// The jobs read for `run` recently enough to show again.
    fn remembered(&self, run: &RunIdentity) -> Option<Vec<CheckRecord>> {
        let known = self.known.borrow();
        let known = known.as_ref()?;
        let age = self.clock.elapsed().saturating_sub(known.read_at);
        (known.run == *run && age < JOBS_MAX_AGE).then(|| known.jobs.clone())
    }

    /// The jobs of `run`, read again unless they are remembered.
    async fn current_jobs(
        &self,
        run: RunIdentity,
        token: &Secret,
    ) -> Result<(Vec<CheckRecord>, Completeness), FetchFailure> {
        if let Some(jobs) = self.remembered(&run) {
            return Ok((jobs, Completeness::Complete));
        }
        let (jobs, completeness) = self.jobs(run.0, token).await?;
        // Only a whole list is worth showing again; a partial one is read
        // again at the next tick.
        *self.known.borrow_mut() = (completeness == Completeness::Complete).then(|| KnownJobs {
            run,
            jobs: jobs.clone(),
            read_at: self.clock.elapsed(),
        });
        Ok((jobs, completeness))
    }

    /// Path of the run under its repository.
    fn run_path(&self) -> String {
        let target = self.target;
        format!(
            "/repos/{}/actions/runs/{}",
            target.repository, target.run_id
        )
    }

    /// Send a GET request and decode a usable reply.
    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        token: &Secret,
    ) -> Result<T, FetchFailure> {
        let response = self.api.get(path, token).await;
        decode(response)
    }

    /// Read every job of `attempt`, or as many as the bound allows.
    async fn jobs(
        &self,
        attempt: u64,
        token: &Secret,
    ) -> Result<(Vec<CheckRecord>, Completeness), FetchFailure> {
        let mut jobs = Vec::new();
        let mut page = 1_usize;
        loop {
            let path = format!(
                "{}/attempts/{attempt}/jobs?per_page={JOBS_PER_PAGE}&page={page}",
                self.run_path()
            );
            let reply: JobsReply = self.get(&path, token).await?;
            let is_last_page = reply.jobs.is_empty();
            jobs.extend(reply.jobs.into_iter().map(job_record));
            if jobs.len() >= reply.total_count {
                return Ok((jobs, Completeness::Complete));
            }
            if is_last_page {
                // GitHub promised more jobs than it returned, as happens
                // when the list changes between pages; a later read can be
                // whole.
                let reason = IncompleteReason::InconsistentRead;
                return Ok((jobs, Completeness::Incomplete(reason)));
            }
            if jobs.len() >= MAX_RECORDS {
                let reason = IncompleteReason::CollectionLimit;
                return Ok((jobs, Completeness::Incomplete(reason)));
            }
            page += 1;
        }
    }
}

/// Decode a reply GitHub answered successfully.
fn decode<T: DeserializeOwned>(
    response: Result<Response<Bytes>, ApiError>,
) -> Result<T, FetchFailure> {
    let response = usable(response)?;
    serde_json::from_slice(response.body()).map_err(|_| FetchFailure::Protocol)
}

/// Convert one job into a display record.
fn job_record(job: JobReply) -> CheckRecord {
    CheckRecord {
        state: rest_state(job.status.as_deref(), job.conclusion.as_deref()),
        name: job.name,
        kind: CheckKind::Job,
        url: job.html_url,
        app: None,
        app_id: None,
        is_required: None,
    }
}

impl<H: HttpPort, C: Clock, P: TokenProvider> SnapshotSource for RunSnapshots<'_, H, C, P> {
    async fn fetch(&self) -> Result<Snapshot, FetchFailure> {
        let token = self.tokens.fresh().await?;
        let run: RunReply = self.get(&self.run_path(), &token).await?;
        let head_sha = CommitSha::parse(&run.head_sha).ok_or(FetchFailure::Protocol)?;
        let identity = (
            run.run_attempt,
            run.status.clone(),
            run.conclusion.clone(),
            head_sha.clone(),
        );
        let (jobs, completeness) = self.current_jobs(identity, &token).await?;
        let evidence = CheckRecord {
            state: rest_state(run.status.as_deref(), run.conclusion.as_deref()),
            name: run.name.unwrap_or_else(|| UNNAMED_RUN.to_owned()),
            kind: CheckKind::WorkflowRun,
            url: run.html_url,
            app: None,
            app_id: None,
            is_required: None,
        };
        Ok(Snapshot {
            requirements: None,
            head_sha,
            base: Base::default(),
            pr_state: PrState::Open,
            attempt: Some(run.run_attempt),
            checks: vec![evidence],
            jobs,
            completeness,
            observed_at: self.clock.now(),
        })
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
