//! Select a review without coupling the result to a terminal or a transport.
//!
//! The caller binds the loaders to a resolved repository and pull number.
//! Only this projection interprets discussion and file selection together.

use crate::review_threads::{should_load_thread, thread_for_comment};
use crate::reviews::{PullRequestReview, latest_reviews};
use crate::summary::summarize_files;
use crate::{FetchOptions, ReviewThread, VkError};

/// The selection attached to a resolved pull request.
#[derive(Clone, Copy)]
pub(crate) struct Selection<'a> {
    /// Explicit discussion, taking precedence over file restrictions.
    pub comment: Option<u64>,
    /// File restrictions for a normal review.
    pub files: &'a [String],
    /// Include threads against older diff revisions.
    pub show_outdated: bool,
}

/// Stable reasons for an empty review, independent of wording.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Empty {
    /// No unresolved threads.
    NoThreads,
    /// No threads match the selected files.
    NoFiles,
    /// The requested thread exists on an older revision.
    Outdated,
}

impl Empty {
    /// Describe an empty file projection without involving the renderer.
    fn for_files(files: &[String]) -> Self {
        if files.is_empty() {
            Self::NoThreads
        } else {
            Self::NoFiles
        }
    }
}

/// Current review presentation data. A timeline can use a separate projection.
#[derive(Debug)]
pub(crate) struct Review {
    /// Count of selected comments by file.
    pub summary: Vec<(String, usize)>,
    /// Most recent reviews by author.
    pub reviews: Vec<PullRequestReview>,
    /// Comments retained by the selection.
    pub threads: Vec<ReviewThread>,
}

/// The renderer has no selection policy or empty-state inference.
#[derive(Debug)]
pub(crate) enum Report {
    /// No selected comments.
    Empty(Empty),
    /// All data needed to render a review.
    Selected(Review),
}

/// Selection before reviews are loaded, retaining the reason for no output.
pub(crate) enum Selected {
    /// No review data is needed for the selected threads.
    Empty(Empty),
    /// Threads selected for the grouped review.
    Threads(Vec<ReviewThread>),
}

/// Select threads without network or terminal effects.
///
/// # Errors
///
/// Returns [`VkError::ResourceNotFound`] with [`crate::MissingResource::Comment`]
/// when an explicit discussion is absent.
pub(crate) fn select(
    selection: Selection<'_>,
    all: Vec<ReviewThread>,
) -> Result<Selected, VkError> {
    let selected = match selection.comment {
        Some(comment_id) => {
            let thread = thread_for_comment(all, comment_id)
                .ok_or(crate::MissingResource::Comment(comment_id))?;
            if thread.is_outdated && !selection.show_outdated {
                return Ok(Selected::Empty(Empty::Outdated));
            }
            vec![thread]
        }
        None => filter_threads_by_files(all, selection),
    };
    if selected.is_empty() {
        Ok(Selected::Empty(Empty::for_files(selection.files)))
    } else {
        Ok(Selected::Threads(selected))
    }
}

/// Recheck the shared selection policy for in-memory domain values.
fn filter_threads_by_files(
    threads: Vec<ReviewThread>,
    selection: Selection<'_>,
) -> Vec<ReviewThread> {
    let options = FetchOptions {
        include_outdated: selection.show_outdated,
        files: selection.files.to_vec(),
        ..FetchOptions::default()
    };
    threads
        .into_iter()
        .filter(|thread| should_load_thread(thread, false, &options))
        .collect()
}

/// Project the shipped grouped review from already selected threads and reviews.
///
/// Other crate front ends can reuse this value without parsing terminal output.
/// The proposed timeline needs its own projection from the underlying full reads.
pub(crate) fn project(threads: Vec<ReviewThread>, reviews: Vec<PullRequestReview>) -> Report {
    Report::Selected(Review {
        summary: summarize_files(&threads),
        reviews: latest_reviews(reviews),
        threads,
    })
}

/// Run the two reads in order. Skip review loading for an empty selection.
pub(crate) async fn load<T, R>(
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
        include_outdated: selection.show_outdated,
        files: selection.files.to_vec(),
        comment: selection.comment,
    })
    .await?;
    match select(selection, all)? {
        Selected::Empty(reason) => Ok(Report::Empty(reason)),
        Selected::Threads(threads) => Ok(project(threads, reviews().await?)),
    }
}

#[cfg(test)]
mod tests;
