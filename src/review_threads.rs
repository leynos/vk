//! Helpers for fetching and filtering pull request review threads from the
//! GitHub API.
//!
//! The private wire adapter retrieves pages. This module owns plain review
//! thread values and selects discussions by status, file, or explicit comment
//! before loading the remaining comments of retained threads.

use std::collections::HashSet;

use crate::ref_parser::RepoInfo;
use crate::{GraphQLClient, PageInfo, VkError};

mod wire;

/// A selected thread whose first comment page may have a continuation.
struct PendingThread {
    /// Plain discussion values from the first page.
    thread: ReviewThread,
    /// Cursor for additional comments in this discussion.
    page_info: PageInfo,
}

/// A completed review thread independent of GraphQL pagination.
#[derive(Debug, Default)]
pub struct ReviewThread {
    /// Global thread identifier.
    pub id: String,
    /// Whether GitHub marks this discussion resolved.
    pub is_resolved: bool,
    /// Whether this discussion belongs to an older diff.
    pub is_outdated: bool,
    /// Fully loaded comments.
    pub comments: Vec<ReviewComment>,
}

/// A review comment used by selection and presentation.
#[derive(Debug, Default)]
pub struct ReviewComment {
    /// Comment body in Markdown.
    pub body: String,
    /// Diff hunk surrounding the comment.
    pub diff_hunk: String,
    /// Original line position.
    pub original_position: Option<i32>,
    /// Current line position.
    pub position: Option<i32>,
    /// Repository-relative file path.
    pub path: String,
    /// Web permalink.
    pub url: String,
    /// Author when available.
    pub author: Option<User>,
}

/// Minimal author identity.
#[derive(Debug, Default, Clone)]
pub struct User {
    /// GitHub login.
    pub login: String,
}

/// Options controlling which review threads to include.
///
/// `include_resolved` retains resolved discussions; `include_outdated` keeps
/// outdated threads. Keeping both `false` shows only current unresolved
/// discussions.
///
/// # Examples
/// ```
/// use vk::review_threads::FetchOptions;
/// let opts = FetchOptions { include_resolved: false, include_outdated: true, ..Default::default() };
/// assert!(!opts.include_resolved, "resolved discussions remain hidden");
/// ```
#[derive(Debug, Clone, Default)]
pub struct FetchOptions {
    /// Retain resolved threads when true.
    pub include_resolved: bool,
    /// Keep outdated threads when true.
    pub include_outdated: bool,
    /// File paths for ordinary review selection.
    pub files: Vec<String>,
    /// Explicit comment to find across all thread pages.
    pub comment: Option<u64>,
}

impl FetchOptions {
    /// Show only current unresolved threads.
    #[must_use]
    #[cfg(test)]
    pub fn unresolved_current() -> Self {
        Self {
            include_resolved: false,
            include_outdated: true,
            files: Vec::new(),
            comment: None,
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
/// let repo = RepoInfo { owner: "o".into(), name: "r".into() };
/// let threads = vk::review_threads::fetch_review_threads_with_options(
///     &client,
///     &repo,
///     1,
///     vk::FetchOptions { include_resolved: true, include_outdated: false, ..Default::default() },
/// ).await?;
/// assert!(!threads.is_empty(), "expected review threads");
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
    let threads = wire::list_threads(client, repo, number).await?;

    let mut selected = Vec::new();
    for PendingThread {
        mut thread,
        page_info,
    } in threads
    {
        validate_comment_paths(&thread)?;
        let has_more_comments = page_info.has_next_page;
        if !should_load_thread(&thread, has_more_comments, &options) {
            continue;
        }
        if page_info.next_cursor()?.is_some() {
            thread
                .comments
                .extend(wire::load_more_comments(client, &thread.id, page_info).await?);
        }
        validate_comment_paths(&thread)?;
        if !should_load_thread(&thread, false, &options) {
            continue;
        }
        selected.push(thread);
    }
    Ok(selected)
}

/// Validate every loaded comment before selection can hide malformed data.
fn validate_comment_paths(thread: &ReviewThread) -> Result<(), VkError> {
    for (index, comment) in thread.comments.iter().enumerate() {
        if comment.path.trim().is_empty() {
            return Err(VkError::EmptyCommentPath {
                thread_id: thread.id.clone().into_boxed_str(),
                index,
            });
        }
    }
    Ok(())
}

/// Select a thread before fetching its remaining comment pages.
///
/// An explicit comment may occur on a later page, so every thread remains a
/// candidate until the full comment search completes.
fn should_load_thread(
    thread: &ReviewThread,
    has_more_comments: bool,
    options: &FetchOptions,
) -> bool {
    if options.comment.is_some() {
        return true;
    }
    (options.include_resolved || !thread.is_resolved)
        && (options.include_outdated || !thread.is_outdated)
        && (options.files.is_empty()
            || thread
                .comments
                .first()
                .map_or(has_more_comments, |comment| {
                    options.files.iter().any(|file| file == &comment.path)
                }))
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

/// Filter review threads to those whose first comment matches one of `files`.
///
/// Returns the original collection when `files` is empty.
///
/// # Examples
///
/// ```
/// use vk::review_threads::{
///     filter_threads_by_files, ReviewComment, ReviewThread,
/// };
/// let threads = vec![
///     ReviewThread {
///         comments: vec![ReviewComment { path: "src/lib.rs".into(), ..Default::default() }],
///         ..Default::default()
///     },
///     ReviewThread {
///         comments: vec![ReviewComment { path: "README.md".into(), ..Default::default() }],
///         ..Default::default()
///     },
/// ];
/// let filtered = filter_threads_by_files(threads, &[String::from("README.md")]);
/// assert_eq!(filtered.len(), 1);
/// let path = filtered
///     .first()
///     .and_then(|t| t.comments.first())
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
/// # use vk::review_threads::{
/// #     thread_for_comment, ReviewComment, ReviewThread,
/// # };
/// let threads = vec![ReviewThread {
///     comments: vec![
///             ReviewComment {
///                 url: "https://example.com#discussion_r1".into(),
///                 ..Default::default()
///             },
///             ReviewComment {
///                 url: "https://example.com#discussion_r2".into(),
///                 ..Default::default()
///             },
///         ],
///     ..Default::default()
/// }];
/// let thread = thread_for_comment(threads, 2).expect("thread present");
/// assert_eq!(thread.comments.len(), 1);
/// ```
#[must_use]
pub fn thread_for_comment(threads: Vec<ReviewThread>, comment_id: u64) -> Option<ReviewThread> {
    // GitHub permalinks to review comments end with `#discussion_r<ID>` as
    // noted in GitHub's "linking to a pull request comment" docs, so matching
    // by suffix is reliable
    let suffix = format!("#discussion_r{comment_id}");
    threads.into_iter().find_map(|mut t| {
        if let Some(idx) = t.comments.iter().position(|c| c.url.ends_with(&suffix)) {
            let remaining = t.comments.split_off(idx);
            t.comments = remaining;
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

/// Decode existing GraphQL fixtures through the same private wire projection.
#[cfg(test)]
pub(crate) fn decode_fixture_threads(
    value: serde_json::Value,
) -> Result<Vec<ReviewThread>, serde_json::Error> {
    let threads: Vec<wire::WireThread> = serde_json::from_value(value)?;
    Ok(threads
        .into_iter()
        .map(|thread| thread.into_domain().thread)
        .collect())
}
