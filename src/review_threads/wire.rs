//! GraphQL wire layer for review-thread fetching.
//!
//! This submodule holds the transport-facing shapes for the review-thread and
//! comment queries: the [`GraphQLQuery`] operations, the [`CursorVariables`]
//! implementations that drive pagination, the private envelope structs used to
//! decode each response, and map them into the parent module's domain types.
//! Keeping the wire shapes here isolates the generated-type-adjacent decoding
//! from the fetching and filtering behaviour in the parent module.

use graphql_client::GraphQLQuery;
use serde::Deserialize;

use crate::api::{CursorVariables, PageInfo};
// `graphql_client` resolves the `URI` scalar (the comment `url` field) to a
// type of the same name in scope of the threads/comment derives; the shared
// alias supplies it.
use super::{PendingThread, ReviewComment, ReviewThread, User};
use crate::api::scalars::URI;
use crate::{GraphQLClient, MissingResource, VkError, ref_parser::RepoInfo};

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
    pub(super) repository: Option<Repository>,
}

/// Repository envelope in a review-thread response.
#[derive(Debug, Deserialize, Default)]
pub(super) struct Repository {
    /// Pull request containing the review threads.
    #[serde(rename = "pullRequest")]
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
    #[serde(default, deserialize_with = "crate::api::deserialize::nullable_nodes")]
    pub nodes: Vec<T>,
    /// Pagination metadata for this connection.
    #[serde(rename = "pageInfo")]
    pub page_info: PageInfo,
}

/// The paginated review-thread connection returned by GitHub.
pub(super) type ReviewThreadConnection = Connection<WireThread>;
/// The paginated review-comment connection returned by GitHub.
pub(super) type CommentConnection = Connection<WireComment>;

/// Wire fields of a single review thread.
#[derive(Debug, Deserialize, Default)]
pub(super) struct WireThread {
    /// Global identifier of the review thread.
    pub(super) id: String,
    #[serde(rename = "isResolved")]
    /// Whether the thread has been resolved.
    pub(super) is_resolved: bool,
    #[serde(default, rename = "isOutdated")]
    /// Whether the thread refers to an outdated diff.
    pub(super) is_outdated: bool,
    /// Comments belonging to the thread.
    pub(super) comments: CommentConnection,
}

impl WireThread {
    /// Separate the completed domain value from its pending cursor.
    pub(super) fn into_domain(self) -> PendingThread {
        let Connection { nodes, page_info } = self.comments;
        PendingThread {
            thread: ReviewThread {
                id: self.id,
                is_resolved: self.is_resolved,
                is_outdated: self.is_outdated,
                comments: nodes.into_iter().map(WireComment::into_domain).collect(),
            },
            page_info,
        }
    }
}

/// Wire fields of a single review comment.
#[derive(Debug, Deserialize, Default)]
pub(super) struct WireComment {
    /// Comment body in Markdown.
    pub(super) body: String,
    #[serde(rename = "diffHunk")]
    /// Diff hunk surrounding the comment.
    pub(super) diff_hunk: String,
    #[serde(rename = "originalPosition")]
    /// Original line position before later diffs moved the comment.
    pub(super) original_position: Option<i32>,
    /// Current line position, when GitHub provides one.
    pub(super) position: Option<i32>,
    /// Repository-relative path containing the comment.
    pub(super) path: String,
    /// Web URL for the comment.
    pub(super) url: String,
    /// Author of the comment, when available.
    pub(super) author: Option<WireUser>,
}

impl WireComment {
    /// Remove decoding concerns from a comment used by the application.
    pub(super) fn into_domain(self) -> ReviewComment {
        ReviewComment {
            body: self.body,
            diff_hunk: self.diff_hunk,
            original_position: self.original_position,
            position: self.position,
            path: self.path,
            url: self.url,
            author: self.author.map(|author| User {
                login: author.login,
            }),
        }
    }
}

/// Fetch the first comment page of every thread and retain its cursor.
pub(super) async fn list_threads(
    client: &GraphQLClient,
    repo: &RepoInfo,
    number: u64,
) -> Result<Vec<PendingThread>, VkError> {
    let gql_number = i64::from(i32::try_from(number).map_err(|_| VkError::InvalidNumber)?);
    let variables = threads_query::Variables {
        owner: repo.owner.clone(),
        name: repo.name.clone(),
        number: gql_number,
        cursor: None,
    };
    client
        .paginate_operation_as::<ThreadsQuery, ThreadData, WireThread, _, VkError>(
            variables,
            None,
            |data: ThreadData| {
                let repository = data.repository.ok_or(MissingResource::Repository)?;
                let pull_request = repository
                    .pull_request
                    .ok_or(MissingResource::PullRequest(number))?;
                let connection = pull_request.review_threads;
                Ok((connection.nodes, connection.page_info))
            },
        )
        .await
        .map(|threads| threads.into_iter().map(WireThread::into_domain).collect())
}

/// Fetch remaining comments of one retained thread as domain values.
pub(super) async fn load_more_comments(
    client: &GraphQLClient,
    thread_id: &str,
    page_info: PageInfo,
) -> Result<Vec<ReviewComment>, VkError> {
    let Some(cursor) = page_info.next_cursor()? else {
        return Ok(Vec::new());
    };
    let variables = comment_query::Variables {
        id: thread_id.to_string(),
        cursor: None,
    };
    let more = client
        .paginate_operation_as::<CommentQuery, NodeWrapper<CommentNode>, WireComment, _, VkError>(
            variables,
            Some(cursor.to_string()),
            |wrapper: NodeWrapper<CommentNode>| {
                let connection = wrapper
                    .node
                    .ok_or_else(|| VkError::MissingThreadNode {
                        thread_id: thread_id.into(),
                    })?
                    .comments;
                Ok((connection.nodes, connection.page_info))
            },
        )
        .await?;
    Ok(more.into_iter().map(WireComment::into_domain).collect())
}

/// Wire fields of a comment author.
#[derive(Debug, Deserialize, Default, Clone)]
pub(super) struct WireUser {
    /// GitHub login for the user.
    pub(super) login: String,
}
