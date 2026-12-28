//! Pagination helpers for the GraphQL client.

use super::GraphQLClient;
use super::metrics::record_page_limit;
use crate::VkError;
use crate::api::{CursorHistory, CursorVariables, page_limit_error, page_limit_exceeded};
use serde::de::DeserializeOwned;

/// Advance pagination only when the API returned a new cursor.
fn next_cursor(
    cursor_history: &mut CursorHistory,
    page_info: &crate::PageInfo,
) -> Result<Option<String>, VkError> {
    let Some(next) = page_info.next_cursor()? else {
        return Ok(None);
    };
    cursor_history.record_next(next)?;
    Ok(Some(next.to_owned()))
}

impl GraphQLClient {
    /// Fetch and concatenate all pages of a codegen'd operation, decoding each
    /// page into `T` rather than the generated `ResponseData`.
    ///
    /// This is the paginated counterpart to
    /// [`run_operation_as`](Self::run_operation_as): the query is built from `Q`
    /// (so the selection is schema-checked at compile time) and the cursor is
    /// advanced through the [`CursorVariables`] impl, while each page body is
    /// deserialized into the hand-written domain struct `T`. It is used by the
    /// paginated operations whose generated `ResponseData` would be stricter
    /// than the documented behaviour the tests and fixtures depend on (the
    /// review-thread listing, per-thread comment paging, and the reviews
    /// listing).
    ///
    /// Pagination rejects any repeated cursor and stops after 1000 pages if
    /// the API misbehaves. Any items fetched before an error are discarded.
    ///
    /// # Errors
    ///
    /// Propagates any [`VkError`] returned by the underlying request or the
    /// `map` closure, and returns [`VkError::BadResponse`] if a cursor repeats
    /// or the page cap is exceeded.
    pub(crate) async fn paginate_operation_as<Q, T, Item, Mapper>(
        &self,
        variables: Q::Variables,
        start_cursor: Option<String>,
        mut map: Mapper,
    ) -> Result<Vec<Item>, VkError>
    where
        Q: graphql_client::GraphQLQuery,
        Q::Variables: CursorVariables + Clone,
        T: DeserializeOwned,
        Mapper: FnMut(T) -> Result<(Vec<Item>, crate::PageInfo), VkError>,
    {
        let mut items = Vec::new();
        let mut cursor = start_cursor;
        let mut cursor_history = CursorHistory::new(cursor.as_deref());
        let mut pages_seen = 0usize;
        loop {
            pages_seen += 1;
            if page_limit_exceeded(pages_seen) {
                record_page_limit();
                return Err(page_limit_error());
            }
            let mut vars = variables.clone();
            let request_cursor = cursor.take();
            vars.set_cursor(request_cursor.clone());
            let data = self.run_operation_as::<Q, T>(vars).await?;
            let (mut page, info) = map(data)?;
            items.append(&mut page);
            let Some(next) = next_cursor(&mut cursor_history, &info)? else {
                break;
            };
            cursor = Some(next);
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    //! Tests typed cursor traversal against a scripted GraphQL server.
    //!
    //! They exercise [`GraphQLClient::paginate_operation_as`],
    //! [`CursorVariables`], cursor advancement, and pagination error handling.

    use super::*;
    use crate::api::CursorVariables;
    use crate::test_utils::start_server;
    use graphql_client::GraphQLQuery;

    /// Minimal paginated operation used to exercise [`CursorVariables`] and
    /// [`GraphQLClient::paginate_operation_as`] against the scripted stub server.
    #[derive(GraphQLQuery)]
    #[graphql(
        schema_path = "graphql/schema.docs.graphql",
        query_path = "graphql/test_pagination.graphql",
        variables_derives = "Clone",
        response_derives = "Debug, Clone, PartialEq"
    )]
    struct PageTestQuery;

    impl CursorVariables for page_test_query::Variables {
        fn set_cursor(&mut self, cursor: Option<String>) {
            self.cursor = cursor;
        }
    }

    /// Extract repository names and pagination info from one page.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "paginate_operation mappers must return Result"
    )]
    fn map_page(
        data: page_test_query::ResponseData,
    ) -> Result<(Vec<String>, crate::PageInfo), VkError> {
        let repositories = data.viewer.repositories;
        let names = repositories
            .nodes
            .into_iter()
            .flatten()
            .flatten()
            .map(|node| node.name)
            .collect();
        let page = repositories.page_info;
        Ok((
            names,
            crate::PageInfo {
                has_next_page: page.has_next_page,
                end_cursor: page.end_cursor,
            },
        ))
    }

    /// Build a page body with one repository and the given pagination cursor.
    fn page_body(name: &str, has_next: bool, end_cursor: Option<&str>) -> String {
        serde_json::json!({
            "data": {
                "viewer": {
                    "repositories": {
                        "nodes": [{ "name": name }],
                        "pageInfo": {
                            "hasNextPage": has_next,
                            "endCursor": end_cursor,
                        }
                    }
                }
            }
        })
        .to_string()
    }

    /// Run the standard typed pagination operation against scripted page bodies.
    async fn paginate_page_bodies(
        page_bodies: Vec<String>,
    ) -> Result<(Result<Vec<String>, VkError>, usize), Box<dyn std::error::Error>> {
        let server = start_server(page_bodies)?;
        let result = server
            .client
            .paginate_operation_as::<PageTestQuery, page_test_query::ResponseData, String, _>(
                page_test_query::Variables { cursor: None },
                None,
                map_page,
            )
            .await;
        let hits = server.hits.load(std::sync::atomic::Ordering::SeqCst);
        server.join.shutdown().await;
        Ok((result, hits))
    }

    #[test]
    fn set_cursor_replaces_the_cursor_field() {
        let mut vars = page_test_query::Variables { cursor: None };
        vars.set_cursor(Some("after-1".to_owned()));
        assert_eq!(
            vars.cursor.as_deref(),
            Some("after-1"),
            "set cursor replaces the cursor field"
        );
        vars.set_cursor(None);
        assert_eq!(vars.cursor, None, "set cursor replaces the cursor field");
    }

    #[tokio::test]
    #[expect(
        clippy::panic_in_result_fn,
        reason = "Propagate setup errors and assert results"
    )]
    async fn paginate_operation_concatenates_all_pages() -> Result<(), Box<dyn std::error::Error>> {
        let (result, hits) = paginate_page_bodies(vec![
            page_body("a", true, Some("c1")),
            page_body("b", false, None),
        ])
        .await?;
        let items = result.expect("pagination succeeds");
        assert_eq!(
            items,
            vec!["a".to_owned(), "b".to_owned()],
            "paginate operation concatenates all pages"
        );
        assert_eq!(hits, 2, "paginate operation concatenates all pages");

        Ok(())
    }

    /// The cursor characterization: the cursor
    /// supplied to the paginator must land in the request's
    /// `variables.cursor`, overwriting any stale value already present in the
    /// base variables.
    #[rstest::rstest]
    #[case::no_prior_cursor(None)]
    #[case::overwrites_stale_cursor(Some("stale"))]
    #[tokio::test]
    async fn paginate_operation_sends_cursor_in_request_variables(
        #[case] prior: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let crate::test_utils::TestClient {
            client,
            requests: captured,
            join,
            ..
        } = super::super::tests::mock_server_with_capture()?;
        let _ = client
            .paginate_operation_as::<PageTestQuery, serde_json::Value, String, _>(
                page_test_query::Variables {
                    cursor: prior.map(ToOwned::to_owned),
                },
                Some("fresh".to_owned()),
                |_page| {
                    Ok((
                        Vec::new(),
                        crate::PageInfo {
                            has_next_page: false,
                            end_cursor: None,
                        },
                    ))
                },
            )
            .await
            .expect("single page");
        join.shutdown().await;
        super::super::tests::assert_cursor_in_request(&captured, "fresh");

        Ok(())
    }

    #[tokio::test]
    #[expect(
        clippy::panic_in_result_fn,
        reason = "Propagate setup errors and assert results"
    )]
    async fn paginate_operation_discards_items_before_an_error()
    -> Result<(), Box<dyn std::error::Error>> {
        let error_body = serde_json::json!({
            "errors": [{ "message": "boom" }]
        })
        .to_string();
        let server = start_server(vec![page_body("a", true, Some("c1")), error_body])?;
        let result = server
            .client
            .paginate_operation_as::<PageTestQuery, page_test_query::ResponseData, String, _>(
                page_test_query::Variables { cursor: None },
                None,
                map_page,
            )
            .await;
        assert!(
            matches!(result, Err(VkError::ApiErrors(_))),
            "expected the second page's GraphQL error to abort the traversal, got {result:?}"
        );
        server.join.shutdown().await;

        Ok(())
    }

    #[tokio::test]
    #[expect(
        clippy::panic_in_result_fn,
        reason = "Propagate setup errors and assert results"
    )]
    async fn paginate_operation_stops_at_the_page_limit() -> Result<(), Box<dyn std::error::Error>>
    {
        let pages = (0..crate::api::MAX_PAGES)
            .map(|page| page_body("item", true, Some(&format!("next-{page}"))))
            .collect();
        let server = start_server(pages)?;

        let result = server
            .client
            .paginate_operation_as::<PageTestQuery, page_test_query::ResponseData, String, _>(
                page_test_query::Variables { cursor: None },
                None,
                map_page,
            )
            .await;

        assert!(
            matches!(result, Err(VkError::BadResponse(message)) if message.contains("max pages")),
            "paginate operation stops at the page limit"
        );
        assert_eq!(
            server.hits.load(std::sync::atomic::Ordering::SeqCst),
            crate::api::MAX_PAGES,
            "paginate operation stops at the page limit"
        );
        server.join.shutdown().await;

        Ok(())
    }

    #[rstest::rstest]
    #[case::immediate(&["cursor", "cursor"])]
    #[case::non_adjacent(&["a", "b", "a"])]
    #[tokio::test]
    async fn pagination_stops_at_the_first_repeated_cursor(
        #[case] cursors: &[&str],
    ) -> Result<(), Box<dyn std::error::Error>> {
        let pages = cursors
            .iter()
            .enumerate()
            .map(|(index, cursor)| page_body(&format!("page-{index}"), true, Some(cursor)))
            .collect();
        let (result, hits) = paginate_page_bodies(pages).await?;
        assert!(
            matches!(result, Err(VkError::BadResponse(message)) if message.as_ref() == "non-progressing pagination (repeated endCursor)"),
            "reject the cursor cycle {cursors:?}"
        );
        assert_eq!(
            hits,
            cursors.len(),
            "stop at the first repeat in {cursors:?}"
        );

        Ok(())
    }
}
