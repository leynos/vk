//! Bind a generated operation to the shared executor without owning its schema.

use crate::{
    GraphQlError, GraphQlRequest, GraphQlTransport, ResponseObserver, RetryPolicy,
    run_payload_with_transport,
};
use graphql_client::GraphQLQuery;
use http::HeaderMap;
use serde::de::DeserializeOwned;

/// Execute a typed query or mutation and retain response headers.
///
/// `Q` supplies the document and variables. Use `Q::ResponseData` for the
/// generated response, or a consumer-owned decoding target for open enums.
/// See `examples/consumer.rs` for both single and paginated calls.
///
/// # Errors
///
/// Returns a build failure for unencodable variables. Transport and response
/// errors retain their operation context and classification.
pub async fn execute<Q: GraphQLQuery, D: DeserializeOwned>(
    transport: &impl GraphQlTransport<Error = GraphQlError>,
    observer: &impl ResponseObserver,
    variables: Q::Variables,
    policy: RetryPolicy,
) -> Result<(D, HeaderMap), GraphQlError> {
    let body = Q::build_query(variables);
    let operation = body.operation_name;
    let payload = serde_json::to_value(&body).map_err(|source| GraphQlError::RequestBuild {
        context: format!("serializing {operation} variables").into(),
        source: Box::new(source),
    })?;
    let timeout = match policy {
        RetryPolicy::None { request_timeout } => request_timeout,
        RetryPolicy::ReadQueries(config) => config.request_timeout,
    };
    run_payload_with_transport(
        transport,
        observer,
        GraphQlRequest {
            payload: &payload,
            operation,
            timeout,
        },
        policy,
    )
    .await
}
