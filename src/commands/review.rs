//! Select a review without coupling the result to a terminal or a transport.
//!
//! The caller binds the loaders to a resolved repository and pull number.
//! Only this projection interprets discussion and file selection together.

use crate::review_threads::thread_for_comment;
use crate::reviews::{PullRequestReview, latest_reviews};
use crate::summary::summarize_files;
use crate::{FetchOptions, ReviewThread, VkError};

/// The selection attached to a resolved pull request.
pub(super) struct Selection<'a> {
    /// Explicit discussion, taking precedence over file restrictions.
    pub comment: Option<u64>,
    /// File restrictions for a normal review.
    pub files: &'a [String],
    /// Include threads against older diff revisions.
    pub show_outdated: bool,
}

/// Stable reasons for an empty review, independent of wording.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Empty {
    /// No unresolved threads.
    NoThreads,
    /// No threads match the selected files.
    NoFiles,
    /// The requested thread exists on an older revision.
    Outdated,
}

/// Current review presentation data. A timeline can use a separate projection.
#[derive(Debug)]
pub(super) struct Review {
    /// Count of selected comments by file.
    pub summary: Vec<(String, usize)>,
    /// Most recent reviews by author.
    pub reviews: Vec<PullRequestReview>,
    /// Comments retained by the selection.
    pub threads: Vec<ReviewThread>,
}

/// The renderer has no selection policy or empty-state inference.
#[derive(Debug)]
pub(super) enum Report {
    /// No selected comments.
    Empty(Empty),
    /// All data needed to render a review.
    Selected(Review),
}

/// Run the two reads in order. Skip review loading for an empty projection.
pub(super) async fn load<T, R>(
    selection: Selection<'_>,
    threads: impl FnOnce(FetchOptions) -> T,
    reviews: impl FnOnce() -> R,
) -> Result<Report, VkError>
where
    T: Future<Output = Result<Vec<ReviewThread>, VkError>>,
    R: Future<Output = Result<Vec<PullRequestReview>, VkError>>,
{
    let explicit = selection.comment.is_some();
    let all = threads(FetchOptions {
        include_resolved: explicit,
        include_outdated: explicit || selection.show_outdated,
        files: selection.files.to_vec(),
        comment: selection.comment,
    })
    .await?;
    let selected = match selection.comment {
        Some(comment_id) => {
            let thread = thread_for_comment(all, comment_id)
                .ok_or(crate::MissingResource::Comment(comment_id))?;
            if thread.is_outdated && !selection.show_outdated {
                return Ok(Report::Empty(Empty::Outdated));
            }
            vec![thread]
        }
        None => all,
    };
    if selected.is_empty() {
        let reason = if selection.files.is_empty() {
            Empty::NoThreads
        } else {
            Empty::NoFiles
        };
        return Ok(Report::Empty(reason));
    }
    Ok(Report::Selected(Review {
        summary: summarize_files(&selected),
        reviews: latest_reviews(reviews().await?),
        threads: selected,
    }))
}

#[cfg(test)]
mod tests;
