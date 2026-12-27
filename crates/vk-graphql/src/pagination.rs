//! Traverse GraphQL connections with one shared cursor loop.
//!
//! `traverse_pages` drives the client collector, branch lookup and review
//! thread lookup. Each caller supplies a page fetcher and a `ControlFlow`
//! visitor. A match breaks traversal before cursor validation. Continuing
//! checks for missing or repeated cursors. The loop allows `MAX_PAGES`
//! (1,000 page fetches) and records the page-limit metric before another
//! fetch. A fetch may issue multiple HTTP requests when it retries. Watch
//! enforces its own 10-page and 1,000-record limits in a separate loop.

use super::error::{GraphQlError, PaginationError};
use super::metrics::record_page_limit;

use serde::Deserialize;
use std::collections::HashSet;
use std::ops::ControlFlow;

/// Maximum number of pages fetched by one pagination traversal.
pub const MAX_PAGES: usize = 1000;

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
    /// use vk_graphql::PageInfo;
    /// let info = PageInfo { has_next_page: true, end_cursor: Some("c1".into()) };
    /// assert_eq!(info.next_cursor().expect("cursor"), Some("c1"));
    /// ```
    /// ```
    /// use vk_graphql::PageInfo;
    /// let info = PageInfo { has_next_page: true, end_cursor: None };
    /// assert!(info.next_cursor().is_err());
    /// ```
    /// ```
    /// use vk_graphql::PageInfo;
    /// let info = PageInfo { has_next_page: false, end_cursor: None };
    /// assert_eq!(info.next_cursor().expect("cursor"), None);
    /// ```
    #[inline]
    #[must_use = "inspect the returned cursor to advance pagination"]
    pub fn next_cursor(&self) -> Result<Option<&str>, GraphQlError> {
        match (self.has_next_page, self.end_cursor.as_deref()) {
            (true, Some(cursor)) => Ok(Some(cursor)),
            (true, None) => Err(PaginationError::MissingCursor {
                page_info: format!("{self:?}").into(),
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
pub struct CursorHistory {
    /// Cursors that have already been used or returned by this traversal.
    seen: HashSet<String>,
}

impl CursorHistory {
    /// Create a history seeded with the cursor used for the first request.
    pub fn new(initial_cursor: Option<&str>) -> Self {
        Self {
            seen: initial_cursor.into_iter().map(ToOwned::to_owned).collect(),
        }
    }

    /// Record a returned cursor, rejecting a cursor that would form a cycle.
    ///
    /// # Errors
    ///
    /// Returns a repeated-cursor error when this traversal has already seen the cursor.
    pub fn record_next(&mut self, cursor: &str) -> Result<(), GraphQlError> {
        if self.seen.insert(cursor.to_string()) {
            Ok(())
        } else {
            Err(PaginationError::RepeatedCursor.into())
        }
    }
}

/// Return whether a one-based page count has exceeded the traversal bound.
const fn page_limit_exceeded(pages_seen: usize) -> bool {
    pages_seen > MAX_PAGES
}

/// Build the shared error returned when a pagination traversal exceeds its cap.
fn page_limit_error() -> GraphQlError {
    PaginationError::PageLimit {
        max_pages: MAX_PAGES,
    }
    .into()
}

/// Traverse GraphQL pages until the connection ends or a visitor finds a value.
///
/// The fetch closure receives the cursor for each request and supplies a page
/// with its page metadata. `visit` can return `Break(found)` before any cursor
/// checks, so a match on the current page needs no further request. For
/// example, a visitor that breaks on page two makes exactly two fetches even
/// when GitHub advertises more pages. A traversal without a match returns
/// `None` after its terminal page.
///
/// # Errors
///
/// Propagates fetch errors and rejects missing or repeated cursors. A
/// non-terminating connection stops after `MAX_PAGES` page fetches and records a
/// page-limit metric before returning `PaginationError::PageLimit`.
pub async fn traverse_pages<Page, Found, E, Fetch, Visit>(
    start_cursor: Option<String>,
    mut fetch: Fetch,
    mut visit: Visit,
) -> Result<Option<Found>, E>
where
    E: From<GraphQlError>,
    Fetch: AsyncFnMut(Option<String>) -> Result<(Page, PageInfo), E>,
    Visit: FnMut(Page) -> ControlFlow<Found, ()>,
{
    let mut cursor = start_cursor;
    let mut history = CursorHistory::new(cursor.as_deref());
    let mut pages_seen = 0;
    loop {
        pages_seen += 1;
        if page_limit_exceeded(pages_seen) {
            record_page_limit();
            return Err(page_limit_error().into());
        }
        let (page, info) = fetch(cursor.take()).await?;
        if let ControlFlow::Break(found) = visit(page) {
            return Ok(Some(found));
        }
        let Some(next) = info.next_cursor().map_err(E::from)? else {
            return Ok(None);
        };
        history.record_next(next).map_err(E::from)?;
        cursor = Some(next.to_owned());
    }
}

/// Set the pagination cursor on a generated `Variables` struct.
///
/// `graphql_client` renders each operation's variables as a typed struct, so
/// cursor injection cannot mutate an untyped JSON map. Paginated operations
/// implement this trait so a typed operation adapter can
/// advance the cursor between pages without knowing the concrete variables
/// type.
///
/// Passing `None` clears the cursor, requesting the first page.
pub trait CursorVariables {
    /// Replace the `after`/`cursor` variable with `cursor`.
    fn set_cursor(&mut self, cursor: Option<String>);
}

#[cfg(test)]
mod tests;
