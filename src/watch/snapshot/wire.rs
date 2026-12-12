//! GraphQL wire shapes for the checks query.
//!
//! The [`WatchPrChecks`] derive validates the operation against the vendored
//! schema at compile time and supplies its variables. The response is decoded
//! into the hand-written shapes below rather than the generated ones: check
//! states stay plain strings so that a value GitHub adds later is classified
//! as unknown instead of failing the whole decode.

use graphql_client::GraphQLQuery;
use serde::Deserialize;

/// Typed `WatchPrChecks` operation: one page of a head commit's checks.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/watch_pr_checks.graphql",
    variables_derives = "Clone, Debug"
)]
pub(super) struct WatchPrChecks;

/// GitHub's object identifier scalar, required by the generated variables.
type GitObjectID = String;
/// GitHub's URI scalar, required by the generated response types.
#[expect(
    clippy::upper_case_acronyms,
    reason = "the name must match the GraphQL scalar for graphql_client codegen"
)]
type URI = String;

/// Response envelope: data, errors, or both.
#[derive(Debug, Deserialize)]
pub(super) struct Envelope {
    /// Operation data, absent when the operation failed outright.
    pub(super) data: Option<Data>,
    /// Errors GitHub reported.
    #[serde(default)]
    pub(super) errors: Vec<WireError>,
}

/// One GraphQL error.
#[derive(Debug, Deserialize)]
pub(super) struct WireError {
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
    /// Rollup, absent when the commit has no checks or statuses.
    pub(super) status_check_rollup: Option<Rollup>,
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
