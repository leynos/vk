//! GraphQL wire layer for review-thread fetching.
//!
//! This submodule holds the transport-facing shapes for the review-thread and
//! comment queries: the [`GraphQLQuery`] operations, the [`CursorVariables`]
//! implementations that drive pagination, the private envelope structs used to
//! decode each response, and the public domain types those envelopes populate.
//! Keeping the wire shapes here isolates the generated-type-adjacent decoding
//! from the fetching and filtering behaviour in the parent module.

use graphql_client::GraphQLQuery;
use serde::Deserialize;

use crate::api::CursorVariables;
// `graphql_client` resolves the `URI` scalar (the comment `url` field) to a
// type of the same name in scope of the threads/comment derives; the shared
// alias supplies it.
use crate::VkError;
use crate::api::scalars::URI;
use crate::boxed::BoxedStr;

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
    pub(super) repository: Repository,
}

/// Repository envelope in a review-thread response.
#[derive(Debug, Deserialize, Default)]
pub(super) struct Repository {
    /// Pull request containing the review threads.
    #[serde(rename = "pullRequest")]
    pub(super) pull_request: PullRequest,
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
pub(super) type ReviewThreadConnection = Connection<ReviewThread>;
/// The paginated review-comment connection returned by GitHub.
pub type CommentConnection = Connection<ReviewComment>;

/// Side of the diff on which the review thread was placed.
#[derive(Debug, Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "UPPERCASE")]
pub enum DiffSide {
    /// The old file, including deletions.
    Left,
    /// The new file, including additions.
    Right,
    /// Older transcripts lack the thread side.
    #[default]
    #[serde(other)]
    Unknown,
}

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
    /// File side shared by the comments, including later pages.
    #[serde(default, rename = "diffSide")]
    pub diff_side: DiffSide,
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
    #[serde(rename = "originalLine")]
    /// Original file line at the end of the commented range.
    pub original_line: Option<i32>,
    /// Current file line at the end of the range, when available.
    pub line: Option<i32>,
    /// Repository-relative path containing the comment.
    pub path: String,
    /// Web URL for the comment.
    pub url: String,
    /// Author of the comment, when available.
    pub author: Option<User>,
}

/// Pagination information returned by GitHub's GraphQL API.
#[derive(Debug, Deserialize, Default, Clone)]
pub struct PageInfo {
    #[serde(rename = "hasNextPage")]
    /// Whether another page is available.
    pub has_next_page: bool,
    #[serde(rename = "endCursor")]
    /// Cursor to use when requesting the next page.
    pub end_cursor: Option<String>,
}

impl PageInfo {
    /// Return the cursor for the next page when available.
    /// Returns `Ok(None)` when there are no more pages.
    ///
    /// # Errors
    ///
    /// Returns [`VkError::BadResponse`] when `has_next_page` is `true` but
    /// `end_cursor` is absent.
    ///
    /// # Examples
    /// ```
    /// use vk::PageInfo;
    /// let info = PageInfo { has_next_page: true, end_cursor: Some("c1".into()) };
    /// assert_eq!(info.next_cursor().expect("cursor"), Some("c1"));
    /// ```
    /// ```
    /// use vk::PageInfo;
    /// let info = PageInfo { has_next_page: true, end_cursor: None };
    /// assert!(info.next_cursor().is_err());
    /// ```
    /// ```
    /// use vk::PageInfo;
    /// let info = PageInfo { has_next_page: false, end_cursor: None };
    /// assert_eq!(info.next_cursor().expect("cursor"), None);
    /// ```
    #[inline]
    #[must_use = "inspect the returned cursor to advance pagination"]
    pub fn next_cursor(&self) -> Result<Option<&str>, VkError> {
        match (self.has_next_page, self.end_cursor.as_deref()) {
            (true, Some(cursor)) => Ok(Some(cursor)),
            (true, None) => Err(VkError::BadResponse(
                format!(
                    "PageInfo invariant violated: hasNextPage=true but endCursor missing | pageInfo: {self:?}"
                )
                .boxed(),
            )),
            (false, _) => Ok(None),
        }
    }
}

/// Minimal user representation for authorship information.
#[derive(Debug, Deserialize, Default, Clone)]
pub struct User {
    /// GitHub login for the user.
    pub login: String,
}

#[cfg(test)]
mod side_tests {
    //! Check transcript side spellings and backwards-compatible defaults.

    #[rstest::rstest]
    #[case::left(Some("LEFT"), "left")]
    #[case::right(Some("RIGHT"), "right")]
    #[case::future(Some("FUTURE"), "unknown")]
    #[case::missing(None, "unknown")]
    fn deserializes_thread_side(#[case] side: Option<&str>, #[case] expected: &str) {
        let mut value = serde_json::json!({"id":"t", "isResolved":false, "comments":{"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}});
        if let Some(side) = side {
            value
                .as_object_mut()
                .expect("thread fixture is an object")
                .insert("diffSide".into(), side.into());
        }
        let thread: super::ReviewThread = serde_json::from_value(value).expect("decode thread");
        let actual = match thread.diff_side {
            super::DiffSide::Left => "left",
            super::DiffSide::Right => "right",
            super::DiffSide::Unknown => "unknown",
        };
        assert_eq!(
            actual, expected,
            "unexpected decoded thread side for {side:?}"
        );
    }
}
