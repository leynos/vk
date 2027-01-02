//! Shared GraphQL operation execution for personal and App-authenticated clients.
//!
//! Commands build `graphql_client` operations the same way whichever identity
//! sends them. [`GraphqlExecutor`] is the small port those commands depend on;
//! [`GraphQLClient`] adapts the personal client, while the App adapter keeps
//! its installation token inside the metered request path.

use graphql_client::GraphQLQuery;
use serde::de::DeserializeOwned;

use crate::VkError;
use crate::api::client::GraphQLClient;
use crate::api::{
    CursorHistory, CursorVariables, page_limit_error, page_limit_exceeded, record_page_limit,
};

/// Executes typed `graphql_client` operations.
pub(crate) trait GraphqlExecutor {
    /// Execute `Q`, decoding the response into `T`.
    ///
    /// # Errors
    ///
    /// Propagates request, decoding, or GraphQL error responses.
    async fn run_operation_as<Q, T>(&self, variables: Q::Variables) -> Result<T, VkError>
    where
        Q: GraphQLQuery,
        T: DeserializeOwned;

    /// Execute mutation `Q`, decoding the response into `T`.
    ///
    /// The personal client keeps its existing retry behaviour. The App
    /// adapter overrides this to send a mutation once and report a lost
    /// response as an uncertain outcome.
    ///
    /// # Errors
    ///
    /// Propagates request, decoding, or GraphQL error responses.
    async fn run_mutation_as<Q, T>(&self, variables: Q::Variables) -> Result<T, VkError>
    where
        Q: GraphQLQuery,
        T: DeserializeOwned,
    {
        self.run_operation_as::<Q, T>(variables).await
    }

    /// Report a mutation whose response did not confirm its effect.
    ///
    /// The personal client treats a missing payload as a bad response, keeping
    /// the established `missing resolveReviewThread` wording. The App adapter
    /// overrides this to report an uncertain outcome because GitHub may
    /// already have applied the mutation.
    fn mutation_unconfirmed(&self, _operation: &'static str) -> VkError {
        VkError::BadResponse("missing resolveReviewThread".into())
    }
}

impl GraphqlExecutor for GraphQLClient {
    async fn run_operation_as<Q, T>(&self, variables: Q::Variables) -> Result<T, VkError>
    where
        Q: GraphQLQuery,
        T: DeserializeOwned,
    {
        Self::run_operation_as::<Q, T>(self, variables).await
    }
}

/// Execute `Q` through `executor`, decoding its generated response type.
///
/// # Errors
///
/// Propagates request, decoding, or GraphQL error responses.
pub(crate) async fn run_operation<E, Q>(
    executor: &E,
    variables: Q::Variables,
) -> Result<Q::ResponseData, VkError>
where
    E: GraphqlExecutor + ?Sized,
    Q: GraphQLQuery,
    Q::ResponseData: DeserializeOwned,
{
    run_operation_as::<E, Q, Q::ResponseData>(executor, variables).await
}

/// Execute `Q` through `executor`, decoding the response into `T`.
///
/// # Errors
///
/// Propagates request, decoding, or GraphQL error responses.
pub(crate) async fn run_operation_as<E, Q, T>(
    executor: &E,
    variables: Q::Variables,
) -> Result<T, VkError>
where
    E: GraphqlExecutor + ?Sized,
    Q: GraphQLQuery,
    T: DeserializeOwned,
{
    executor.run_operation_as::<Q, T>(variables).await
}

/// Advance pagination only when the API returned a new cursor.
fn next_cursor(
    cursor_history: &mut CursorHistory,
    page_info: &crate::PageInfo,
) -> Result<Option<String>, VkError> {
    let Some(next) = page_info.next_cursor()? else {
        return Ok(None);
    };
    cursor_history.record_next(next)?;
    Ok(Some(next.to_string()))
}

/// Fetch and concatenate all pages of a codegen'd operation through `executor`.
///
/// Pagination rejects any repeated cursor and stops after 1000 pages if the
/// API misbehaves. Any items fetched before an error are discarded.
///
/// # Errors
///
/// Propagates any [`VkError`] returned by the underlying request or the
/// `map` closure, and returns [`VkError::BadResponse`] if a cursor repeats or
/// the page cap is exceeded.
pub(crate) async fn paginate_operation_as<E, Q, T, Item, Mapper>(
    executor: &E,
    variables: Q::Variables,
    start_cursor: Option<String>,
    mut map: Mapper,
) -> Result<Vec<Item>, VkError>
where
    E: GraphqlExecutor + ?Sized,
    Q: GraphQLQuery,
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
        let data = run_operation_as::<E, Q, T>(executor, vars).await?;
        let (mut page, info) = map(data)?;
        items.append(&mut page);
        let Some(next) = next_cursor(&mut cursor_history, &info)? else {
            break;
        };
        cursor = Some(next);
    }
    Ok(items)
}
