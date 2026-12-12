//! Read a snapshot of one workflow run through the REST API.
//!
//! The run itself is the evidence a verdict rests on: GitHub decides whether
//! a run passed, including for jobs that are allowed to fail. The jobs of the
//! run's current attempt are read alongside for display. Each request is
//! counted, and the job collection is bounded like any other.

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
use crate::watch::api::{ApiClient, ApiError, Secret};
use crate::watch::auth::TokenProvider;
use crate::watch::clock::Clock;
use crate::watch::http::HttpPort;
use crate::watch::reducer::FetchFailure;
use crate::watch::target::RunTarget;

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

/// Reads snapshots of one workflow run through REST.
pub(crate) struct RunSnapshots<'a, H, C, P> {
    /// Run to read.
    pub(crate) target: &'a RunTarget,
    /// Authenticated request builder.
    pub(crate) api: ApiClient<'a, H>,
    /// Time source.
    pub(crate) clock: &'a C,
    /// Installation token, renewed before it expires.
    pub(crate) tokens: &'a Tokens<'a, C, P>,
}

impl<H: HttpPort, C: Clock, P: TokenProvider> RunSnapshots<'_, H, C, P> {
    /// Path of the run under its repository.
    fn run_path(&self) -> String {
        let target = self.target;
        format!(
            "/repos/{}/{}/actions/runs/{}",
            target.owner, target.repo, target.run_id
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
        let token = self.tokens.current().await?;
        let run: RunReply = self.get(&self.run_path(), &token).await?;
        let (jobs, completeness) = self.jobs(run.run_attempt, &token).await?;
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
            head_sha: run.head_sha,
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
