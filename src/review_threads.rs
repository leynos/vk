//! Helpers for fetching and filtering pull request review threads from the
//! GitHub API.
//!
//! The private wire adapter retrieves pages. This module owns plain review
//! thread values and selects discussions by status, file, or explicit comment
//! before loading the remaining comments of retained threads.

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

/// A selected review thread independent of GraphQL pagination.
#[derive(Debug, Default)]
pub struct ReviewThread {
    /// Global thread identifier.
    pub id: String,
    /// Whether GitHub marks this discussion resolved.
    pub is_resolved: bool,
    /// Whether this discussion belongs to an older diff.
    pub is_outdated: bool,
    /// Loaded comments; consult `comment_state` before treating these as complete.
    pub comments: Vec<ReviewComment>,
    /// Whether loading reached the end or stopped after a hidden match.
    pub comment_state: CommentLoadState,
}

/// Whether a selected thread's comments are guaranteed complete.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CommentLoadState {
    /// Comment loading reached the terminal page.
    #[default]
    Complete,
    /// A hidden outdated target was found, so later pages may remain unread.
    HiddenOutdatedMatch,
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
/// With default options, resolved and outdated threads are omitted.
#[derive(Debug, Clone, Default)]
pub struct FetchOptions {
    /// Retain resolved threads when true.
    pub include_resolved: bool,
    /// Display outdated threads when true. Explicit links search them either way.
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
/// When `options.include_outdated` is false, ordinary listings drop outdated
/// threads before comment pagination. An explicit link still finds an outdated
/// discussion, but a known hidden match needs no continuation. Visible
/// threads have complete comment lists. Hidden matches carry
/// [`CommentLoadState::HiddenOutdatedMatch`] so their comments cannot be
/// mistaken for a complete discussion.
///
/// # Examples
/// For a discussion link, include resolved threads before selecting the comment.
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

    let known_owner = options.comment.and_then(|comment_id| {
        threads.iter().find_map(|pending| {
            comment_position(&pending.thread, comment_id).map(|_| pending.thread.id.clone())
        })
    });
    let mut selected = Vec::new();
    for pending in threads {
        let Some(thread) =
            load_selected_thread(client, pending, &options, known_owner.as_deref()).await?
        else {
            continue;
        };
        selected.push(thread);
        if options.comment.is_some() {
            break;
        }
    }
    Ok(selected)
}

/// Finish a retained discussion only after its initial-page selection.
async fn load_selected_thread(
    client: &GraphQLClient,
    pending: PendingThread,
    options: &FetchOptions,
    known_owner: Option<&str>,
) -> Result<Option<ReviewThread>, VkError> {
    let PendingThread {
        mut thread,
        page_info,
    } = pending;
    if known_owner.is_some_and(|owner| owner != thread.id) || !status_matches(&thread, options) {
        return Ok(None);
    }
    validate_comment_paths(&thread)?;
    match thread_decision(&thread, page_info.has_next_page, options) {
        ThreadDecision::Skip => return Ok(None),
        ThreadDecision::Retain => {
            if is_hidden_outdated_target(&thread, options) {
                thread.comment_state = CommentLoadState::HiddenOutdatedMatch;
            }
            return Ok(Some(thread));
        }
        ThreadDecision::Continue => {}
    }
    page_info.next_cursor()?;
    let hidden_target = options
        .comment
        .filter(|_| thread.is_outdated && !options.include_outdated)
        .map(|id| format!("#discussion_r{id}"));
    let (comments, found_hidden_target) =
        wire::load_more_comments(client, &thread.id, page_info, |page| {
            hidden_target
                .as_ref()
                .is_some_and(|suffix| page.iter().any(|comment| comment.url.ends_with(suffix)))
        })
        .await?;
    thread.comments.extend(comments);
    if found_hidden_target {
        thread.comment_state = CommentLoadState::HiddenOutdatedMatch;
    }
    validate_comment_paths(&thread)?;
    Ok(should_load_thread(&thread, false, options).then_some(thread))
}

/// Identify a hidden explicit target already present on the first page.
fn is_hidden_outdated_target(thread: &ReviewThread, options: &FetchOptions) -> bool {
    thread.is_outdated
        && !options.include_outdated
        && options
            .comment
            .is_some_and(|comment_id| comment_position(thread, comment_id).is_some())
}

/// Validate included comments before a file filter can hide malformed data.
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

/// Status eligibility shared by loading and final selection.
fn status_matches(thread: &ReviewThread, options: &FetchOptions) -> bool {
    options.comment.is_some()
        || ((options.include_resolved || !thread.is_resolved)
            && (options.include_outdated || !thread.is_outdated))
}

/// Whether a thread is discarded, retained as-is, or needs continuation.
#[derive(PartialEq, Eq)]
enum ThreadDecision {
    /// The thread cannot satisfy the requested selection.
    Skip,
    /// The available comments are enough for the selected outcome.
    Retain,
    /// More comments are needed to display or find the selection.
    Continue,
}

/// Decide selection and comment loading from plain thread values.
///
/// A populated initial page gives the file selection evidence for a review
/// thread, whose comments belong to one file. Empty pages with a continuation
/// remain provisional. An explicit comment can occur on a later page.
fn thread_decision(
    thread: &ReviewThread,
    has_more_comments: bool,
    options: &FetchOptions,
) -> ThreadDecision {
    if !status_matches(thread, options) {
        return ThreadDecision::Skip;
    }
    if let Some(decision) = explicit_comment_decision(thread, has_more_comments, options) {
        return decision;
    }
    let matches_file = matches_file_filter(thread, options);
    if !(matches_file || is_provisional_empty_page(thread, has_more_comments)) {
        return ThreadDecision::Skip;
    }
    if has_more_comments {
        ThreadDecision::Continue
    } else {
        ThreadDecision::Retain
    }
}

/// Return a known permalink outcome without requesting unnecessary pages.
fn explicit_comment_decision(
    thread: &ReviewThread,
    has_more_comments: bool,
    options: &FetchOptions,
) -> Option<ThreadDecision> {
    let comment_id = options.comment?;
    let has_target = comment_position(thread, comment_id).is_some();
    if has_target && is_hidden_outdated(thread, options) {
        Some(ThreadDecision::Retain)
    } else if !has_target && !has_more_comments {
        Some(ThreadDecision::Skip)
    } else if has_more_comments {
        Some(ThreadDecision::Continue)
    } else {
        Some(ThreadDecision::Retain)
    }
}

/// The default listing suppresses outdated threads.
fn is_hidden_outdated(thread: &ReviewThread, options: &FetchOptions) -> bool {
    thread.is_outdated && !options.include_outdated
}

/// Match a thread's initial comment paths against a requested file filter.
fn matches_file_filter(thread: &ReviewThread, options: &FetchOptions) -> bool {
    options.files.is_empty()
        || thread
            .comments
            .iter()
            .any(|comment| options.files.iter().any(|file| file == &comment.path))
}

/// An empty initial page may still reveal a matching file later.
fn is_provisional_empty_page(thread: &ReviewThread, has_more_comments: bool) -> bool {
    thread.comments.is_empty() && has_more_comments
}

/// Whether a thread remains a candidate after applying the shared policy.
pub(crate) fn should_load_thread(
    thread: &ReviewThread,
    has_more_comments: bool,
    options: &FetchOptions,
) -> bool {
    thread_decision(thread, has_more_comments, options) != ThreadDecision::Skip
}

/// Position of a GitHub review comment in a domain thread.
fn comment_position(thread: &ReviewThread, comment_id: u64) -> Option<usize> {
    let suffix = format!("#discussion_r{comment_id}");
    thread
        .comments
        .iter()
        .position(|comment| comment.url.ends_with(&suffix))
}

/// Find the thread containing `comment_id` and trim preceding comments.
///
/// GitHub review comment permalinks always end with `#discussion_r<ID>`.
/// See <https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/reviewing-changes-in-pull-requests/commenting-on-a-pull-request#linking-to-a-pull-request-comment>.
///
/// # Examples
///
/// A link to the second comment selects its entire thread.
#[must_use]
pub fn thread_for_comment(threads: Vec<ReviewThread>, comment_id: u64) -> Option<ReviewThread> {
    threads.into_iter().find_map(|mut thread| {
        let index = comment_position(&thread, comment_id)?;
        thread.comments = thread.comments.split_off(index);
        Some(thread)
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_options;

#[cfg(test)]
pub(crate) use wire::decode_fixture_threads;
