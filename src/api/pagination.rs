//! Pagination helpers for cursor-based GraphQL connections.

use super::error::{GraphQlError, PaginationError};
use crate::boxed::BoxedStr;
use serde::Deserialize;
use std::collections::HashSet;

/// Maximum number of pages fetched by one pagination traversal.
pub(crate) const MAX_PAGES: usize = 1000;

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
    /// Returns [`GraphQlError::Pagination`] when `has_next_page` is `true` but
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
    pub fn next_cursor(&self) -> Result<Option<&str>, GraphQlError> {
        match (self.has_next_page, self.end_cursor.as_deref()) {
            (true, Some(cursor)) => Ok(Some(cursor)),
            (true, None) => Err(PaginationError::MissingCursor {
                page_info: format!("{self:?}").boxed(),
            }
            .into()),
            (false, _) => Ok(None),
        }
    }
}

/// Cursor history shared by the crate's GraphQL pagination traversals.
///
/// It owns the cycle-detection invariant for paginators that advance through
/// opaque cursors. Callers seed it with an optional initial cursor and record
/// each cursor returned by the server before making the next request.
pub(crate) struct CursorHistory {
    /// Cursors that have already been used or returned by this traversal.
    seen: HashSet<String>,
}

impl CursorHistory {
    /// Create a history seeded with the cursor used for the first request.
    pub(crate) fn new(initial_cursor: Option<&str>) -> Self {
        Self {
            seen: initial_cursor.into_iter().map(ToOwned::to_owned).collect(),
        }
    }

    /// Record a returned cursor, rejecting a cursor that would form a cycle.
    pub(crate) fn record_next(&mut self, cursor: &str) -> Result<(), GraphQlError> {
        if self.seen.insert(cursor.to_string()) {
            Ok(())
        } else {
            Err(PaginationError::RepeatedCursor.into())
        }
    }
}

/// Return whether a one-based page count has exceeded the traversal bound.
pub(crate) const fn page_limit_exceeded(pages_seen: usize) -> bool {
    pages_seen > MAX_PAGES
}

/// Build the shared error returned when a pagination traversal exceeds its cap.
pub(crate) fn page_limit_error() -> GraphQlError {
    PaginationError::PageLimit {
        max_pages: MAX_PAGES,
    }
    .into()
}

/// Set the pagination cursor on a generated `Variables` struct.
///
/// `graphql_client` renders each operation's variables as a typed struct, so
/// cursor injection cannot mutate an untyped JSON map. Paginated operations
/// implement this trait so [`super::GraphQLClient::paginate_operation_as`] can
/// advance the cursor between pages without knowing the concrete variables
/// type.
///
/// Passing `None` clears the cursor, requesting the first page.
pub(crate) trait CursorVariables {
    /// Replace the `after`/`cursor` variable with `cursor`.
    fn set_cursor(&mut self, cursor: Option<String>);
}

#[cfg(test)]
mod tests;
