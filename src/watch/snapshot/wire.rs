//! GraphQL wire shapes for the checks query.
//!
//! The [`WatchPrChecks`] derive validates the operation against the vendored
//! schema at compile time and supplies its variables. The response is decoded
//! into the hand-written shapes below rather than the generated ones: check
//! states stay plain strings so that a value GitHub adds later is classified
//! as unknown instead of failing the whole decode. The request and the
//! classification of GitHub's reply live here too, so a change of query
//! shape stays out of the snapshot reader.

use chrono::{DateTime as ChronoDateTime, Utc};
use graphql_client::GraphQLQuery;
use http::Response;
use hyper::body::Bytes;
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::response::usable;
use crate::api::scalars::DateTime;
use crate::watch::api::{ApiClient, ApiError, Secret};
use crate::watch::clock::Clock;
use crate::watch::http::HttpPort;
use crate::watch::reducer::FetchFailure;
use crate::watch::target::PullRequestTarget;

/// Typed `WatchPrChecks` operation: one page of a head commit's checks.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/watch_pr_checks.graphql",
    variables_derives = "Clone, Debug"
)]
struct WatchPrChecks;

/// GitHub's object identifier scalar, required by the generated variables.
type GitObjectID = String;
/// GitHub's URI scalar, required by the generated response types.
#[expect(
    clippy::upper_case_acronyms,
    reason = "the name must match the GraphQL scalar for graphql_client codegen"
)]
type URI = String;

/// One page of a pull request's check rollup to request.
pub(super) struct Page<'a> {
    /// Pull request being watched.
    pub(super) target: &'a PullRequestTarget,
    /// Cursor after the previous page, if any.
    pub(super) cursor: Option<String>,
}

impl<'a> Page<'a> {
    /// Bind a cursor to the pull request it pages through.
    pub(super) fn new(target: &'a PullRequestTarget, cursor: Option<String>) -> Self {
        Self { target, cursor }
    }
}

/// Read the checks identified by `page` using the supplied credential.
///
/// # Errors
///
/// Returns the classified failure when the request cannot be built or sent,
/// when GitHub refuses it, or when it answers only part of the query.
pub(super) async fn read_page<H: HttpPort, C: Clock>(
    api: &ApiClient<'_, H>,
    token: &Secret,
    page: Page<'_>,
    clock: &C,
) -> Result<Data, FetchFailure> {
    let variables = watch_pr_checks::Variables {
        owner: page.target.owner.clone(),
        name: page.target.repo.clone(),
        number: i64::try_from(page.target.number).map_err(|_| FetchFailure::InvalidRequest)?,
        cursor: page.cursor,
    };
    let body = serde_json::to_value(WatchPrChecks::build_query(variables))
        .map_err(|_| FetchFailure::InvalidRequest)?;
    decode(api.graphql(token, &body).await, clock.now())
}

/// Classify a transport result and decode the response data.
fn decode(
    response: Result<Response<Bytes>, ApiError>,
    now: ChronoDateTime<Utc>,
) -> Result<Data, FetchFailure> {
    let response = usable(response, now)?;
    let envelope: Envelope = serde_json::from_slice(response.body()).map_err(|error| {
        tracing::debug!(%error, "the checks response did not have the expected shape");
        FetchFailure::Protocol
    })?;
    let has_error_kind = |kind: &str| {
        envelope
            .errors
            .iter()
            .any(|error| error.kind.as_deref() == Some(kind))
    };
    if has_error_kind("RATE_LIMITED") {
        return Err(FetchFailure::Transient);
    }
    if has_error_kind("NOT_FOUND") || has_error_kind("FORBIDDEN") {
        return Err(FetchFailure::AccessDenied);
    }
    // Any other error means GitHub could not answer the whole query. Partial
    // data must not be mistaken for the full evidence.
    if !envelope.errors.is_empty() {
        tracing::debug!(errors = ?envelope.errors, "GitHub could not answer the checks query");
        return Err(FetchFailure::Protocol);
    }
    envelope.data.ok_or(FetchFailure::Protocol)
}

/// Response envelope: data, errors, or both.
#[derive(Debug, Deserialize)]
struct Envelope {
    /// Operation data, absent when the operation failed outright.
    data: Option<Data>,
    /// Errors GitHub reported.
    #[serde(default)]
    errors: Vec<WireError>,
}

/// One GraphQL error.
#[derive(Debug, Deserialize)]
struct WireError {
    /// GitHub's error category, such as `RATE_LIMITED` or `NOT_FOUND`.
    #[serde(rename = "type")]
    pub(super) kind: Option<String>,
}

/// Top-level response data.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Data {
    /// The repository, absent when it is not accessible.
    pub(super) repository: Option<Repository>,
    /// Cost accounting for this request.
    pub(super) rate_limit: Option<RateLimit>,
}

/// Point cost of one request.
#[derive(Debug, Deserialize)]
pub(super) struct RateLimit {
    /// Points charged.
    pub(super) cost: u32,
}

/// Repository wrapper.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Repository {
    /// The pull request, absent when it does not exist.
    pub(super) pull_request: Option<PullRequest>,
}

/// Pull request identity and its head commit.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PullRequest {
    /// `OPEN`, `CLOSED`, or `MERGED`.
    pub(super) state: String,
    /// Full SHA of the head.
    pub(super) head_ref_oid: String,
    /// Name of the base branch.
    pub(super) base_ref_name: String,
    /// Full SHA of the base branch.
    pub(super) base_ref_oid: String,
    /// The last commit, which carries the rollup.
    pub(super) commits: Commits,
    /// The commit GitHub would create by merging, when it has made one.
    #[serde(default)]
    pub(super) potential_merge_commit: Option<MergeCommit>,
}

/// The test merge commit, as far as its own statuses go.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MergeCommit {
    /// Present when anything has reported on the merge commit itself.
    pub(super) status_check_rollup: Option<IgnoredAny>,
}

/// Commit connection.
#[derive(Debug, Deserialize)]
pub(super) struct Commits {
    /// At most one node: the last commit.
    /// A null node is a commit the credential cannot read.
    #[serde(default)]
    pub(super) nodes: Vec<Option<CommitNode>>,
}

/// Pull request commit wrapper.
#[derive(Debug, Deserialize)]
pub(super) struct CommitNode {
    /// The commit.
    pub(super) commit: Commit,
}

/// A commit and its check rollup.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Commit {
    /// Full SHA.
    pub(super) oid: String,
    /// The commit's check suites, absent from a reply that omits them.
    #[serde(default)]
    pub(super) check_suites: Option<Suites>,
    /// Rollup, absent when the commit has no checks or statuses.
    pub(super) status_check_rollup: Option<Rollup>,
}

/// The check suites of a commit, as many as one page holds.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Suites {
    /// How many suites the commit has, listed or not.
    pub(super) total_count: usize,
    /// The suites listed.
    pub(super) nodes: Vec<Option<Suite>>,
}

/// One check suite, with what orders it within its workflow.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Suite {
    /// Identifier the suite's check runs name.
    pub(super) database_id: Option<u64>,
    /// When the suite was created.
    pub(super) created_at: Option<DateTime>,
    /// The workflow run, absent for a suite no workflow created.
    pub(super) workflow_run: Option<SuiteRun>,
}

/// The workflow run behind a suite.
#[derive(Debug, Deserialize)]
pub(super) struct SuiteRun {
    /// The workflow it ran.
    pub(super) workflow: Option<Workflow>,
}

/// A workflow.
#[derive(Debug, Deserialize)]
pub(super) struct Workflow {
    /// Identifier shared by every run of the workflow.
    #[serde(default, rename = "databaseId")]
    pub(super) database_id: Option<u64>,
}

/// Check rollup wrapper.
#[derive(Debug, Deserialize)]
pub(super) struct Rollup {
    /// One page of contexts.
    pub(super) contexts: Contexts,
}

/// One page of checks and statuses.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Contexts {
    /// Paging state.
    pub(super) page_info: PageInfo,
    /// Contexts; a null entry is one the credential cannot read.
    #[serde(default)]
    pub(super) nodes: Vec<Option<RollupNode>>,
}

/// Paging state of a connection.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PageInfo {
    /// Whether another page exists.
    pub(super) has_next_page: bool,
    /// Cursor for the next page.
    pub(super) end_cursor: Option<String>,
}

/// A check run or a status context.
#[derive(Debug, Deserialize)]
#[serde(tag = "__typename")]
pub(super) enum RollupNode {
    /// A check run.
    #[serde(rename_all = "camelCase")]
    CheckRun {
        /// Identifier, assigned in increasing order, so a rerun's is larger.
        #[serde(default)]
        database_id: Option<u64>,
        /// Check name.
        name: String,
        /// Lifecycle status.
        status: String,
        /// Conclusion, once completed.
        conclusion: Option<String>,
        /// Whether GitHub requires it for the pull request to merge.
        #[serde(default)]
        is_required: Option<bool>,
        /// Link to details.
        details_url: Option<String>,
        /// Owning suite.
        check_suite: Option<CheckSuite>,
    },
    /// A commit status.
    #[serde(rename_all = "camelCase")]
    StatusContext {
        /// Context name.
        context: String,
        /// Status state.
        state: String,
        /// Whether GitHub requires it for the pull request to merge.
        #[serde(default)]
        is_required: Option<bool>,
        /// Link to details.
        target_url: Option<String>,
    },
    /// A context kind added after this program was written.
    #[serde(other)]
    Other,
}

/// Check suite wrapper.
#[derive(Debug, Deserialize)]
pub(super) struct CheckSuite {
    /// Identifier of the suite; a rerun's runs join the suite they replace.
    #[serde(default, rename = "databaseId")]
    pub(super) database_id: Option<u64>,
    /// App that created the suite.
    pub(super) app: Option<App>,
}

/// A GitHub App.
#[derive(Debug, Deserialize)]
pub(super) struct App {
    /// URL-safe app name.
    pub(super) slug: String,
    /// Identifier a required check can be bound to.
    #[serde(default, rename = "databaseId")]
    pub(super) database_id: Option<u64>,
}
