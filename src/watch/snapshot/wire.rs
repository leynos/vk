//! GraphQL wire shapes for the checks query.
//!
//! The [`WatchPrChecks`] derive validates the operation against the vendored
//! schema at compile time and supplies its variables. The response is decoded
//! into the hand-written shapes below rather than the generated ones: check
//! states stay plain strings so that a value GitHub adds later is classified
//! as unknown instead of failing the whole decode. The quota-admitted watch
//! transport sends one attempt through the shared GraphQL decoder.

use graphql_client::GraphQLQuery;
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::response::transport_failure;
use crate::api::client::port::{
    GraphQlHttpResponse, GraphQlRequest, GraphQlTransport, GraphQlTransportError, ResponseMetadata,
};
use crate::api::client::request_loop::{NoopObserver, SingleAttemptError, run_payload_once};
use crate::api::scalars::{DateTime, GitObjectID, URI};
use crate::api::{GraphQlError, PageInfo};
use crate::watch::api::{ApiClient, Secret};
use crate::watch::http::{HttpPort, REQUEST_TIMEOUT};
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

/// Bind the shared one-attempt GraphQL core to watch's admitted HTTP client.
struct WatchTransport<'a, 'b, H> {
    /// The client that owns authentication, admission, and request accounting.
    api: &'a ApiClient<'b, H>,
    /// The installation token for this snapshot page.
    token: &'a Secret,
}

impl<H: HttpPort> GraphQlTransport for WatchTransport<'_, '_, H> {
    type Error = FetchFailure;

    async fn send(
        &self,
        request: GraphQlRequest<'_>,
    ) -> Result<GraphQlHttpResponse, GraphQlTransportError<FetchFailure>> {
        // ApiClient's HttpPort uses the same short-request deadline and
        // bounded collector; this adapter must not add an unadmitted retry.
        let response = self
            .api
            .graphql(self.token, request.payload)
            .await
            .map_err(transport_failure)
            .map_err(GraphQlTransportError::new)?;
        let (head, body) = response.into_parts();
        let metadata = ResponseMetadata {
            status: head.status.as_u16(),
            headers: head.headers.clone(),
            observed: self.api.observed_at(),
        };
        // Lossy text conversion would change check names before matching them.
        // Leave HTTP refusals to the shared status and quota classifier.
        let malformed_success = match head.status {
            http::StatusCode::OK => std::str::from_utf8(&body).is_err(),
            status => status.is_success(),
        };
        if malformed_success {
            return Err(GraphQlTransportError::with_response(
                FetchFailure::Protocol,
                metadata,
            ));
        }
        GraphQlHttpResponse::from_parts_at(metadata.status, head.headers, body, metadata.observed)
            .map_err(|_| GraphQlTransportError::with_response(FetchFailure::Protocol, metadata))
    }
}

/// Read the page of `target`'s checks that begins at `cursor`.
///
/// # Errors
///
/// Returns the classified failure when the request cannot be built or sent,
/// when GitHub refuses it, or when it answers only part of the query.
pub(super) async fn read_page<H: HttpPort>(
    api: &ApiClient<'_, H>,
    token: &Secret,
    target: &PullRequestTarget,
    cursor: Option<String>,
) -> Result<Data, FetchFailure> {
    let variables = watch_pr_checks::Variables {
        owner: target.owner.clone(),
        name: target.repo.clone(),
        number: crate::api::scalars::graphql_number(target.number).ok_or(FetchFailure::Protocol)?,
        cursor,
    };
    let query = WatchPrChecks::build_query(variables);
    let body = serde_json::to_value(&query).map_err(|_| FetchFailure::Protocol)?;
    let transport = WatchTransport { api, token };
    run_payload_once::<_, _, Data>(
        &transport,
        &NoopObserver,
        GraphQlRequest {
            payload: &body,
            operation: query.operation_name,
            timeout: REQUEST_TIMEOUT,
        },
    )
    .await
    .map(|(data, _headers)| data)
    .map_err(classify_failure)
}

/// Preserve watch's failure policy at the shared GraphQL boundary.
fn classify_failure(error: SingleAttemptError<FetchFailure>) -> FetchFailure {
    if error.response().is_some_and(is_transient_response) {
        return FetchFailure::Transient;
    }
    match error {
        SingleAttemptError::Transport(error) => error.error,
        SingleAttemptError::Protocol { error, .. } => classify_graphql_error(error),
    }
}

/// A post-header failure still retains the server's status and limit headers.
fn is_transient_response(response: &ResponseMetadata) -> bool {
    let Ok(status) = ::http::StatusCode::from_u16(response.status) else {
        return false;
    };
    status.is_server_error()
        || crate::github_rate_limit::classify(status, &response.headers, &[], response.observed)
            .is_some()
}

/// Map a completed response's GraphQL failure to watch's decision categories.
fn classify_graphql_error(error: GraphQlError) -> FetchFailure {
    match error {
        GraphQlError::RateLimit { .. }
        | GraphQlError::ServerRetryAfter { .. }
        | GraphQlError::Timeout { .. }
        | GraphQlError::Transport { .. }
        | GraphQlError::BodyRead { .. } => FetchFailure::Transient,
        GraphQlError::HttpStatus { status, .. } if status >= 500 => FetchFailure::Transient,
        GraphQlError::HttpStatus {
            status: 401 | 403 | 404,
            ..
        } => FetchFailure::AccessDenied,
        GraphQlError::ApiErrors { errors, .. } => {
            let has_kind = |kind: &str| {
                errors
                    .iter()
                    .any(|error| error.kind.as_deref() == Some(kind))
            };
            if has_kind("RATE_LIMITED") {
                FetchFailure::Transient
            } else if has_kind("NOT_FOUND") || has_kind("FORBIDDEN") {
                FetchFailure::AccessDenied
            } else {
                // Partial data cannot stand in for all of the checks.
                FetchFailure::Protocol
            }
        }
        _ => FetchFailure::Protocol,
    }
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

#[cfg(test)]
#[path = "wire/tests.rs"]
mod tests;
