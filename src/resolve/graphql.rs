//! Resolve review discussions using domain pages and a private GraphQL adapter.
//!
//! The lookup examines each thread's first 100 comments. The GitHub schema
//! does not expose a flat pull-request review-comment connection, so a comment
//! beyond that per-thread limit is reported as a truncated lookup.

#![cfg_attr(
    test,
    expect(
        clippy::unused_async_trait_impl,
        reason = "automock generates async trait impls that never await"
    )
)]

use std::ops::ControlFlow;

use super::CommentRef;
use crate::api::{PageInfo, traverse_pages};
use crate::{GraphQLClient, MissingResource, VkError};

mod wire;

/// A page of candidate threads and its continuation cursor.
#[derive(Debug, Clone)]
pub(crate) struct ThreadLookupPage {
    /// Threads available for a comment-id search.
    pub(crate) threads: Vec<Option<ThreadCandidate>>,
    /// Cursor to the next thread page.
    pub(crate) page_info: PageInfo,
}

/// Plain candidate for a review-comment lookup.
#[derive(Debug, Clone)]
pub(crate) struct ThreadCandidate {
    /// GitHub global thread ID.
    pub(crate) id: String,
    /// Database IDs of comments returned in the first comment page.
    pub(crate) comment_ids: Vec<String>,
    /// Whether GitHub omitted later comments of this thread.
    pub(crate) comments_truncated: bool,
    /// A null comment list or entry prevents a confirmed negative lookup.
    pub(crate) comments_incomplete: bool,
}

#[cfg(test)]
use mockall::automock;

/// Parameters for one thread-page request.
#[derive(Debug)]
pub(crate) struct ReviewCommentsQuery<'a> {
    /// Repository owner login.
    pub owner: &'a str,
    /// Repository name.
    pub name: &'a str,
    /// Pull request number.
    pub number: u64,
    /// Cursor after which to fetch the next page.
    pub after: Option<String>,
}

/// Read one domain page of candidate threads.
#[cfg_attr(test, automock)]
#[allow(clippy::ref_option, reason = "automock generates &Option")]
pub(crate) trait ReviewCommentsFetcher {
    /// Fetch one page of review threads and their initial comments.
    #[expect(
        clippy::elidable_lifetime_names,
        reason = "automock requires explicit lifetime for query struct"
    )]
    async fn fetch_review_comments<'a>(
        &self,
        query: ReviewCommentsQuery<'a>,
    ) -> Result<ThreadLookupPage, VkError>;
}

/// Evidence retained while searching one page for a discussion comment.
struct PageSearch {
    /// Owning thread, if the target was found.
    thread_id: Option<String>,
    /// A thread has further comments beyond this query's fixed cap.
    comments_truncated: bool,
    /// Null thread or comment nodes prevent a confirmed negative result.
    incomplete: bool,
}

/// Find a comment's owning thread among one page of plain candidates.
fn find_thread_in_page(threads: Vec<Option<ThreadCandidate>>, target: &str) -> PageSearch {
    let mut comments_truncated = false;
    let mut incomplete = false;
    for thread in threads {
        let Some(thread) = thread else {
            incomplete = true;
            continue;
        };
        if thread.comment_ids.iter().any(|id| id == target) {
            return PageSearch {
                thread_id: Some(thread.id),
                comments_truncated,
                incomplete,
            };
        }
        comments_truncated |= thread.comments_truncated;
        incomplete |= thread.comments_incomplete;
    }
    PageSearch {
        thread_id: None,
        comments_truncated,
        incomplete,
    }
}

/// Return the terminal error after all candidate pages are examined.
fn thread_lookup_error(comment_id: u64, comments_truncated: bool, incomplete: bool) -> VkError {
    if incomplete {
        VkError::IncompleteDiscussion { comment_id }
    } else if comments_truncated {
        VkError::TruncatedDiscussion { comment_id }
    } else {
        MissingResource::Comment(comment_id).into()
    }
}

/// Find the review thread containing the requested comment.
///
/// # Errors
///
/// Propagates page, cursor, or lookup errors without treating them as absence.
pub(crate) async fn get_thread_id(
    gql: &impl ReviewCommentsFetcher,
    reference: CommentRef<'_>,
) -> Result<String, VkError> {
    let target = reference.comment_id.to_string();
    let mut comments_truncated = false;
    let mut incomplete = false;
    let found: Option<String> = traverse_pages(
        None,
        |after| async {
            let page = gql
                .fetch_review_comments(ReviewCommentsQuery {
                    owner: &reference.repo.owner,
                    name: &reference.repo.name,
                    number: reference.pull_number,
                    after,
                })
                .await?;
            Ok::<_, VkError>((page.threads, page.page_info))
        },
        |threads| {
            let search = find_thread_in_page(threads, &target);
            if let Some(id) = search.thread_id {
                return ControlFlow::Break(id);
            }
            comments_truncated |= search.comments_truncated;
            incomplete |= search.incomplete;
            ControlFlow::Continue(())
        },
    )
    .await?;
    found.ok_or_else(|| thread_lookup_error(reference.comment_id, comments_truncated, incomplete))
}

/// Mark a review thread resolved through the private GraphQL adapter.
///
/// # Errors
///
/// Propagates transport, decoding, and mutation errors.
pub(crate) async fn resolve_thread(gql: &GraphQLClient, thread_id: &str) -> Result<(), VkError> {
    wire::resolve_thread(gql, thread_id).await
}

#[cfg(test)]
mod tests;
