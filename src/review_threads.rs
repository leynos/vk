//! Helpers for fetching and filtering pull request review threads from the
//! GitHub API.
//!
//! The module defines GraphQL response structures and helpers to retrieve
//! review threads and their comments. Helpers hide outdated threads by
//! default, keeping output focused on current discussions. Callers can opt
//! in to outdated threads via `fetch_review_threads_with_options` or the
//! CLI flag `--show-outdated`. Utilities for filtering threads by file
//! path are also provided.

use std::collections::HashSet;

use crate::api::GraphqlExecutor;
use crate::boxed::BoxedStr;
use crate::ref_parser::RepoInfo;
use crate::{GraphQLClient, VkError};

mod wire;

pub use wire::{
    CommentConnection, CommentQuery, PageInfo, ReviewComment, ReviewThread, ThreadsQuery, User,
};
use wire::{CommentNode, NodeWrapper, ThreadData, comment_query, threads_query};

/// Options controlling which review threads to include.
///
/// `include_resolved` retains resolved discussions; `include_outdated` keeps
/// outdated threads. Keeping both `false` shows only current unresolved
/// discussions.
///
/// # Examples
/// ```
/// use vk::review_threads::FetchOptions;
/// let opts = FetchOptions { include_resolved: false, include_outdated: true };
/// assert!(!opts.include_resolved);
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct FetchOptions {
    /// Retain resolved threads when true.
    pub include_resolved: bool,
    /// Keep outdated threads when true.
    pub include_outdated: bool,
}

impl FetchOptions {
    /// Show only current unresolved threads.
    #[must_use]
    pub const fn unresolved_current() -> Self {
        Self {
            include_resolved: false,
            include_outdated: true,
        }
    }
    /// Show all threads regardless of status.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            include_resolved: true,
            include_outdated: true,
        }
    }
}

/// Fetch all unresolved review threads for a pull request.
///
/// Note:
/// Fetch review threads with optional resolution and outdated filters.
///
/// Pass [`FetchOptions`] to control inclusion of resolved or outdated threads.
/// When `options.include_outdated` is false, outdated threads are dropped before
/// comment pagination, avoiding unnecessary HTTP calls. Pagination is exhausted
/// so returned threads contain complete comment lists.
///
/// # Examples
/// ```no_run
/// use vk::{api::GraphQLClient, ref_parser::RepoInfo};
/// # async fn run() -> Result<(), vk::VkError> {
/// let client = GraphQLClient::new("token", None).expect("client");
/// let repo = RepoInfo::new("o", "r").expect("valid repository");
/// let threads = vk::review_threads::fetch_review_threads_with_options(
///     &client,
///     &repo,
///     1,
///     FetchOptions { include_resolved: true, include_outdated: false },
/// ).await?;
/// assert!(!threads.is_empty());
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// Returns [`VkError::InvalidNumber`] if `number` exceeds `i32::MAX`, or a
/// general [`VkError`] if any API request fails or the response is malformed.
pub async fn fetch_review_threads_with_options(
    client: &GraphQLClient,
    repo: &RepoInfo,
    number: u64,
    options: FetchOptions,
) -> Result<Vec<ReviewThread>, VkError> {
    fetch_review_threads_with_executor(
        client,
        repo,
        crate::identifiers::ResourceNumber::parse(number).ok_or(VkError::InvalidNumber)?,
        options,
    )
    .await
}

/// Fetch review threads through any GraphQL executor.
pub(crate) async fn fetch_review_threads_with_executor<E: GraphqlExecutor + ?Sized>(
    client: &E,
    repo: &RepoInfo,
    number: crate::identifiers::ResourceNumber,
    options: FetchOptions,
) -> Result<Vec<ReviewThread>, VkError> {
    let number = number.graphql();

    let variables = threads_query::Variables {
        owner: repo.owner.clone(),
        name: repo.name.clone(),
        number,
        cursor: None,
    };

    let threads =
        crate::api::paginate_operation_as::<E, ThreadsQuery, ThreadData, ReviewThread, _>(
            client,
            variables,
            None,
            |data: ThreadData| {
                let conn = data.repository.pull_request.review_threads;
                Ok((conn.nodes, conn.page_info))
            },
        )
        .await?;

    let mut threads = if options.include_resolved {
        threads
    } else {
        filter_unresolved_threads(threads)
    };

    if !options.include_outdated {
        threads = exclude_outdated_threads(threads);
    }

    for thread in &mut threads {
        let initial = std::mem::take(&mut thread.comments);
        let thread_id = crate::identifiers::ThreadId::parse(&thread.id)
            .ok_or_else(|| VkError::BadResponse("empty review thread ID".into()))?;
        thread.comments = fetch_all_comments(client, &thread_id, initial).await?;
        for (idx, comment) in thread.comments.nodes.iter().enumerate() {
            if comment.path.trim().is_empty() {
                return Err(VkError::EmptyCommentPath {
                    thread_id: thread.id.clone().into_boxed_str(),
                    index: idx,
                });
            }
        }
    }
    Ok(threads)
}

/// Fetch all comments for a thread, following pagination when required.
///
/// # Errors
///
/// Propagates any API or pagination errors from the underlying client.
async fn fetch_all_comments<E: GraphqlExecutor + ?Sized>(
    client: &E,
    thread_id: &crate::identifiers::ThreadId,
    initial: CommentConnection,
) -> Result<CommentConnection, VkError> {
    let CommentConnection {
        nodes: mut comments,
        page_info,
    } = initial;
    if let Some(cursor) = page_info.next_cursor()? {
        let variables = comment_query::Variables {
            id: thread_id.as_str().to_owned(),
            cursor: None,
        };
        let more = crate::api::paginate_operation_as::<
            E,
            CommentQuery,
            NodeWrapper<CommentNode>,
            ReviewComment,
            _,
        >(
            client,
            variables,
            Some(cursor.to_string()),
            |wrapper: NodeWrapper<CommentNode>| {
                let conn = wrapper
                    .node
                    .ok_or_else(|| {
                        VkError::BadResponse(
                            format!("Missing comment node in response for thread {thread_id}")
                                .boxed(),
                        )
                    })?
                    .comments;
                Ok((conn.nodes, conn.page_info))
            },
        )
        .await?;
        comments.extend(more);
    }
    Ok(CommentConnection {
        nodes: comments,
        page_info: PageInfo {
            has_next_page: false,
            end_cursor: None,
        },
    })
}

/// Retain only unresolved review threads.
///
/// # Examples
///
/// ```ignore
/// use vk::review_threads::{filter_unresolved_threads, ReviewThread};
/// let threads = vec![
///     ReviewThread { is_resolved: true, ..Default::default() },
///     ReviewThread { is_resolved: false, ..Default::default() },
/// ];
/// let filtered = filter_unresolved_threads(threads);
/// assert_eq!(filtered.len(), 1);
/// assert!(!filtered[0].is_resolved);
/// ```
#[must_use]
fn filter_unresolved_threads(threads: Vec<ReviewThread>) -> Vec<ReviewThread> {
    threads.into_iter().filter(|t| !t.is_resolved).collect()
}

/// Retain only non-outdated review threads.
///
/// # Examples
///
/// ```ignore
/// use vk::review_threads::{exclude_outdated_threads, ReviewThread};
/// let threads = vec![
///     ReviewThread { is_outdated: true, ..Default::default() },
///     ReviewThread { is_outdated: false, ..Default::default() },
/// ];
/// let filtered = exclude_outdated_threads(threads);
/// assert_eq!(filtered.len(), 1);
/// assert!(!filtered[0].is_outdated);
/// ```
#[must_use]
pub fn exclude_outdated_threads(threads: Vec<ReviewThread>) -> Vec<ReviewThread> {
    threads.into_iter().filter(|t| !t.is_outdated).collect()
}

/// Retain only non-outdated review threads.
/// Alias retained for documentation and CLI consistency.
pub use exclude_outdated_threads as filter_outdated_threads;

/// Filter review threads to those whose first comment matches one of `files`.
///
/// Returns the original collection when `files` is empty.
///
/// # Examples
///
/// ```
/// use vk::review_threads::{
///     filter_threads_by_files, CommentConnection, ReviewComment, ReviewThread,
/// };
/// let threads = vec![
///     ReviewThread {
///         comments: CommentConnection {
///             nodes: vec![ReviewComment { path: "src/lib.rs".into(), ..Default::default() }],
///             ..Default::default()
///         },
///         ..Default::default()
///     },
///     ReviewThread {
///         comments: CommentConnection {
///             nodes: vec![ReviewComment { path: "README.md".into(), ..Default::default() }],
///             ..Default::default()
///         },
///         ..Default::default()
///     },
/// ];
/// let filtered = filter_threads_by_files(threads, &[String::from("README.md")]);
/// assert_eq!(filtered.len(), 1);
/// let path = filtered
///     .first()
///     .and_then(|t| t.comments.nodes.first())
///     .map(|c| c.path.as_str());
/// assert_eq!(path, Some("README.md"));
/// ```
pub fn filter_threads_by_files(threads: Vec<ReviewThread>, files: &[String]) -> Vec<ReviewThread> {
    if files.is_empty() {
        return threads;
    }
    let set: HashSet<&str> = files.iter().map(String::as_str).collect();
    threads
        .into_iter()
        .filter(|t| {
            t.comments
                .nodes
                .first()
                .is_some_and(|c| set.contains(c.path.as_str()))
        })
        .collect()
}
/// Find the thread containing `comment_id` and trim preceding comments.
///
/// GitHub review comment permalinks always end with `#discussion_r<ID>`.
/// See <https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/reviewing-changes-in-pull-requests/commenting-on-a-pull-request#linking-to-a-pull-request-comment>.
///
/// # Examples
///
/// ```
/// # use crate::review_threads::{
/// #     thread_for_comment, CommentConnection, ReviewComment, ReviewThread,
/// # };
/// let threads = vec![ReviewThread {
///     comments: CommentConnection {
///         nodes: vec![
///             ReviewComment {
///                 url: "https://example.com#discussion_r1".into(),
///                 ..Default::default()
///             },
///             ReviewComment {
///                 url: "https://example.com#discussion_r2".into(),
///                 ..Default::default()
///             },
///         ],
///         ..Default::default()
///     },
///     ..Default::default()
/// }];
/// let thread = thread_for_comment(threads, 2).expect("thread present");
/// assert_eq!(thread.comments.nodes.len(), 1);
/// ```
#[must_use]
pub fn thread_for_comment(threads: Vec<ReviewThread>, comment_id: u64) -> Option<ReviewThread> {
    // GitHub permalinks to review comments end with `#discussion_r<ID>` as
    // noted in GitHub's "linking to a pull request comment" docs, so matching
    // by suffix is reliable
    let suffix = format!("#discussion_r{comment_id}");
    threads.into_iter().find_map(|mut t| {
        if let Some(idx) = t
            .comments
            .nodes
            .iter()
            .position(|c| c.url.ends_with(&suffix))
        {
            let remaining = t.comments.nodes.split_off(idx);
            t.comments.nodes = remaining;
            Some(t)
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_options;
