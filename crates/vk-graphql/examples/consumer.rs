//! Run two typed queries against a scripted transport without VK or GitHub credentials.

use graphql_client::GraphQLQuery;
use std::ops::ControlFlow;
use std::time::{Duration, SystemTime};
use vk_graphql::{
    GraphQlError, GraphQlHttpResponse, GraphQlRequest, GraphQlTransport, GraphQlTransportError,
    NoopObserver, PageInfo, RetryPolicy, execute, traverse_pages,
};

/// A single typed record.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "examples/consumer-schema.graphql",
    query_path = "examples/consumer.graphql"
)]
struct Greeting;

/// One page of the sample catalogue.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "examples/consumer-schema.graphql",
    query_path = "examples/consumer.graphql"
)]
struct Catalogue;

/// A local endpoint with exactly two catalogue pages.
struct LocalCatalogue;

impl GraphQlTransport for LocalCatalogue {
    type Error = GraphQlError;
    fn send(
        &self,
        request: GraphQlRequest<'_>,
    ) -> impl Future<Output = Result<GraphQlHttpResponse, GraphQlTransportError<GraphQlError>>>
    {
        std::future::ready(reply(&request).map_err(GraphQlTransportError::new))
    }
}

/// Select the response from the operation and cursor actually sent.
fn reply(request: &GraphQlRequest<'_>) -> Result<GraphQlHttpResponse, GraphQlError> {
    let after = request.payload.pointer("/variables/after");
    let body = match (request.operation, after) {
        ("Greeting", None) => r#"{"data":{"greeting":"Welcome"}}"#,
        ("Catalogue", Some(serde_json::Value::Null)) => {
            r#"{"data":{"catalogue":{"name":"Apple","pageInfo":{"hasNextPage":true,"endCursor":"a"}}}}"#
        }
        ("Catalogue", Some(value)) if value == "a" => {
            r#"{"data":{"catalogue":{"name":"Pear","pageInfo":{"hasNextPage":false,"endCursor":null}}}}"#
        }
        _ => return response(400, "{}", request.operation),
    };
    response(200, body, request.operation)
}

/// Apply the same response bound as a network adapter.
fn response(
    status: u16,
    body: &'static str,
    operation: &str,
) -> Result<GraphQlHttpResponse, GraphQlError> {
    GraphQlHttpResponse::from_parts_at(
        status,
        http::HeaderMap::new(),
        body.into(),
        SystemTime::UNIX_EPOCH,
    )
    .map_err(|_| GraphQlError::BodyLimit {
        context: operation.into(),
    })
}

/// Run one operation without automatic retries.
async fn query<Q: GraphQLQuery>(variables: Q::Variables) -> Result<Q::ResponseData, GraphQlError> {
    let policy = RetryPolicy::None {
        request_timeout: Duration::from_secs(2),
    };
    let (response, _) =
        execute::<Q, Q::ResponseData>(&LocalCatalogue, &NoopObserver, variables, policy).await?;
    Ok(response)
}

/// Convert generated page metadata at the consumer boundary.
async fn page(after: Option<String>) -> Result<(String, PageInfo), GraphQlError> {
    let result = query::<Catalogue>(catalogue::Variables { after })
        .await?
        .catalogue;
    let info = PageInfo {
        has_next_page: result.page_info.has_next_page,
        end_cursor: result.page_info.end_cursor,
    };
    Ok((result.name, info))
}

fn main() -> Result<(), GraphQlError> {
    futures::executor::block_on(run())
}

/// Check both typed operations using an in-memory transport.
async fn run() -> Result<(), GraphQlError> {
    let greeting = query::<Greeting>(greeting::Variables {}).await?;
    assert_eq!(greeting.greeting, "Welcome", "expected the typed greeting");
    let mut names = Vec::new();
    traverse_pages(None, page, |name| {
        names.push(name);
        ControlFlow::<()>::Continue(())
    })
    .await?;
    assert_eq!(
        names,
        ["Apple", "Pear"],
        "expected both catalogue pages in order"
    );
    Ok(())
}
