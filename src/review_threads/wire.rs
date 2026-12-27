//! GraphQL wire layer for review-thread fetching.
//!
//! This submodule holds the transport-facing shapes for the review-thread and
//! comment queries: the [`GraphQLQuery`] operations, the [`CursorVariables`]
//! implementations that drive pagination, the private envelope structs used to
//! decode each response, and the public domain types those envelopes populate.
//! Keeping the wire shapes here isolates the generated-type-adjacent decoding
//! from the fetching and filtering behaviour in the parent module.

use graphql_client::GraphQLQuery;
use serde::{Deserialize, Deserializer, de::Error as _};

use crate::api::{CursorVariables, PageInfo};
// `graphql_client` resolves the `URI` scalar (the comment `url` field) to a
// type of the same name in scope of the threads/comment derives; the shared
// alias supplies it.
use crate::api::scalars::URI;

/// Typed `ThreadsQuery` operation: the paginated review-thread listing.
///
/// The generated `ResponseData` would require `isOutdated` on every thread,
/// but the documented behaviour is that threads missing `isOutdated` are
/// treated as current (see `docs/vk-design.md`). The response is therefore
/// decoded into the hand-written [`ThreadData`] via
/// [`GraphQLClient::paginate_operation_as`], which keeps that `#[serde(default)]`
/// leniency while still validating the query against the vendored schema.
///
/// [`GraphQLClient::paginate_operation_as`]: crate::GraphQLClient::paginate_operation_as
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/review_threads.graphql",
    variables_derives = "Clone",
    response_derives = "Debug, Clone, PartialEq"
)]
pub struct ThreadsQuery;

/// Typed `CommentQuery` operation: per-thread comment paging via `node(id:)`.
///
/// Decoded into the hand-written [`NodeWrapper<CommentNode>`] for consistency
/// with [`ThreadsQuery`] (both populate the shared [`ReviewComment`]) and to
/// avoid mapping the `Node` interface's inline-fragment enum; the fixtures
/// would also satisfy the generated `ResponseData`.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/review_threads.graphql",
    variables_derives = "Clone",
    response_derives = "Debug, Clone, PartialEq"
)]
pub struct CommentQuery;

impl CursorVariables for threads_query::Variables {
    fn set_cursor(&mut self, cursor: Option<String>) {
        self.cursor = cursor;
    }
}

impl CursorVariables for comment_query::Variables {
    fn set_cursor(&mut self, cursor: Option<String>) {
        self.cursor = cursor;
    }
}

/// Envelope for one review-thread query response.
#[derive(Debug, Deserialize, Default)]
pub(super) struct ThreadData {
    /// Repository that owns the requested pull request.
    #[serde(deserialize_with = "crate::api::deserialize::present_or_null")]
    pub(super) repository: Option<Repository>,
}

/// Repository envelope in a review-thread response.
#[derive(Debug, Deserialize, Default)]
pub(super) struct Repository {
    /// Pull request containing the review threads.
    #[serde(rename = "pullRequest")]
    #[serde(deserialize_with = "crate::api::deserialize::present_or_null")]
    pub(super) pull_request: Option<PullRequest>,
}

/// Pull-request envelope in a review-thread response.
#[derive(Debug, Deserialize, Default)]
pub(super) struct PullRequest {
    /// Paginated review threads from the pull request.
    #[serde(rename = "reviewThreads")]
    pub(super) review_threads: ReviewThreadConnection,
}

/// Node-query envelope for a review thread.
#[derive(Debug, Deserialize, Default)]
pub(super) struct NodeWrapper<T> {
    /// Requested node when it exists and has the expected type.
    pub(super) node: Option<T>,
}

/// Review-thread node carrying its comment connection.
#[derive(Debug, Deserialize, Default)]
pub(super) struct CommentNode {
    /// Paginated comments belonging to the review thread.
    pub(super) comments: CommentConnection,
}

/// A paginated GraphQL connection containing nodes and page metadata.
#[derive(Debug, Deserialize, Default)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct Connection<T> {
    /// Items returned for this page of the connection.
    #[serde(deserialize_with = "complete_nodes")]
    pub nodes: Vec<T>,
    /// Pagination metadata for this connection.
    #[serde(rename = "pageInfo")]
    pub page_info: PageInfo,
}

/// A review selection cannot prove absence after a null list or null entry.
///
/// The field is required: an omitted `nodes` key remains a missing-field
/// decoding error, distinct from the explicit null cases rejected here.
fn complete_nodes<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let nodes = Option::<Vec<Option<T>>>::deserialize(deserializer)?
        .ok_or_else(|| D::Error::custom("incomplete review nodes: null list"))?;
    nodes
        .into_iter()
        .map(|node| node.ok_or_else(|| D::Error::custom("incomplete review nodes: null entry")))
        .collect()
}

/// The paginated review-thread connection returned by GitHub.
pub(super) type ReviewThreadConnection = Connection<ReviewThread>;
/// The paginated review-comment connection returned by GitHub.
pub type CommentConnection = Connection<ReviewComment>;

/// Details of a single review thread.
#[derive(Debug, Deserialize, Default)]
pub struct ReviewThread {
    /// Global identifier of the review thread.
    pub id: String,
    #[serde(rename = "isResolved")]
    /// Whether the thread has been resolved.
    pub is_resolved: bool,
    #[serde(default, rename = "isOutdated")]
    /// Whether the thread refers to an outdated diff.
    pub is_outdated: bool,
    /// Comments belonging to the thread.
    pub comments: CommentConnection,
}

/// A single review comment.
#[derive(Debug, Deserialize, Default)]
pub struct ReviewComment {
    /// Comment body in Markdown.
    pub body: String,
    #[serde(rename = "diffHunk")]
    /// Diff hunk surrounding the comment.
    pub diff_hunk: String,
    #[serde(rename = "originalPosition")]
    /// Original line position before later diffs moved the comment.
    pub original_position: Option<i32>,
    /// Current line position, when GitHub provides one.
    pub position: Option<i32>,
    /// Repository-relative path containing the comment.
    pub path: String,
    /// Web URL for the comment.
    pub url: String,
    /// Author of the comment, when available.
    pub author: Option<User>,
}

/// Minimal user representation for authorship information.
#[derive(Debug, Deserialize, Default, Clone)]
pub struct User {
    /// GitHub login for the user.
    pub login: String,
}
