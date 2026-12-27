//! Private GraphQL operations and projection for review-thread resolution.
//!
//! Generated response nodes are converted into plain lookup candidates before
//! the parent module's traversal or test port sees a page.

use graphql_client::GraphQLQuery;
use serde::Deserialize;

use super::{ReviewCommentsFetcher, ReviewCommentsQuery, ThreadCandidate, ThreadLookupPage};
use crate::api::PageInfo;
// The codegen derives look up GitHub's BigInt scalar in this module.
use crate::api::scalars::BigInt;
use crate::{GraphQLClient, MissingResource, VkError};

/// Query thread pages with the first page of each thread's comments.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/resolve.graphql",
    response_derives = "Debug, Clone, PartialEq"
)]
struct ThreadForCommentQuery;

/// Mark a selected review thread resolved.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/resolve.graphql",
    response_derives = "Debug, Clone, PartialEq"
)]
struct ResolveReviewThreadMutation;

/// Require both resource keys while retaining explicit null as absence.
#[derive(Debug, Deserialize)]
struct ThreadPage {
    #[serde(deserialize_with = "crate::api::deserialize::present_or_null")]
    /// Nullable repository resource, required as a response key.
    repository: Option<ThreadRepository>,
}

/// Repository envelope for the generated pull-request connection.
#[derive(Debug, Deserialize)]
struct ThreadRepository {
    #[serde(
        rename = "pullRequest",
        deserialize_with = "crate::api::deserialize::present_or_null"
    )]
    /// Nullable pull request resource, required as a response key.
    pull_request: Option<thread_for_comment_query::ThreadForCommentQueryRepositoryPullRequest>,
}

/// Convert nullable GraphQL nodes into one domain lookup page.
fn project_thread_page(data: ThreadPage, number: u64) -> Result<ThreadLookupPage, VkError> {
    let repository = data.repository.ok_or(MissingResource::Repository)?;
    let pull_request = repository
        .pull_request
        .ok_or(MissingResource::PullRequest(number))?;
    let connection = pull_request.review_threads;
    let threads = connection
        .nodes
        .unwrap_or_else(|| vec![None])
        .into_iter()
        .map(|node| {
            node.map(|thread| {
                let comments = thread.comments.nodes;
                let comments_incomplete = comments.as_ref().is_none_or(|nodes| {
                    nodes.iter().any(|comment| {
                        comment
                            .as_ref()
                            .is_none_or(|comment| comment.full_database_id.is_none())
                    })
                });
                ThreadCandidate {
                    id: thread.id,
                    comment_ids: comments
                        .unwrap_or_default()
                        .into_iter()
                        .flatten()
                        .filter_map(|comment| comment.full_database_id)
                        .collect(),
                    comments_truncated: thread.comments.page_info.has_next_page,
                    comments_incomplete,
                }
            })
        })
        .collect();
    Ok(ThreadLookupPage {
        threads,
        page_info: PageInfo {
            has_next_page: connection.page_info.has_next_page,
            end_cursor: connection.page_info.end_cursor,
        },
    })
}

impl ReviewCommentsFetcher for GraphQLClient {
    #[expect(
        clippy::elidable_lifetime_names,
        reason = "must match the trait's explicit lifetime for automock"
    )]
    async fn fetch_review_comments<'a>(
        &self,
        query: ReviewCommentsQuery<'a>,
    ) -> Result<ThreadLookupPage, VkError> {
        let number =
            crate::api::scalars::graphql_number(query.number).ok_or(VkError::InvalidNumber)?;
        let variables = thread_for_comment_query::Variables {
            owner: query.owner.to_string(),
            name: query.name.to_string(),
            number,
            after: query.after,
        };
        let data = self
            .run_operation_as::<ThreadForCommentQuery, ThreadPage>(variables)
            .await
            .map_err(|error| MissingResource::PullRequest(query.number).classify(error))?;
        project_thread_page(data, query.number)
    }
}

/// Execute the resolve mutation and propagate GraphQL errors.
///
/// # Errors
///
/// Returns a transport, decoding, or mutation error from the client.
pub(super) async fn resolve_thread(gql: &GraphQLClient, thread_id: &str) -> Result<(), VkError> {
    let response = gql
        .run_operation::<ResolveReviewThreadMutation>(resolve_review_thread_mutation::Variables {
            id: thread_id.to_string(),
        })
        .await?;
    response
        .resolve_review_thread
        .map(|_| ())
        .ok_or_else(|| VkError::MissingResolveResult {
            thread_id: thread_id.into(),
        })
}

#[cfg(test)]
mod tests {
    //! Exercise the nullable response projection at the wire boundary.

    use super::*;
    use rstest::rstest;
    use serde_json::json;

    #[rstest]
    #[case::repository(json!({ "repository": null }), MissingResource::Repository)]
    #[case::pull_request(
        json!({ "repository": { "pullRequest": null } }),
        MissingResource::PullRequest(7)
    )]
    fn missing_parent_maps_to_domain_error(
        #[case] value: serde_json::Value,
        #[case] expected: MissingResource,
    ) {
        let data = serde_json::from_value(value).expect("valid nullable parent response");
        let error = project_thread_page(data, 7).expect_err("missing parent");
        assert!(
            matches!(
                &error,
                VkError::ResourceNotFound(actual) if actual == &expected
            ),
            "null parent must remain a semantic absence: {error:?}"
        );
    }

    #[rstest]
    #[case::thread_list(true)]
    #[case::comment_list(false)]
    fn null_lists_project_as_incomplete_evidence(#[case] null_threads: bool) {
        let nodes = if null_threads {
            serde_json::Value::Null
        } else {
            json!([{
                "id": "thread",
                "comments": {
                    "nodes": null,
                    "pageInfo": {"hasNextPage": false, "endCursor": null}
                }
            }])
        };
        let data = serde_json::from_value(json!({ "repository": {
            "pullRequest": { "reviewThreads": {
                "nodes": nodes,
                "pageInfo": {"hasNextPage": false, "endCursor": null}
            }}
        }}))
        .expect("valid nullable list response");
        let page = project_thread_page(data, 7).expect("domain page");
        let candidate = page.threads.first().expect("retain incomplete evidence");
        if null_threads {
            assert!(
                candidate.is_none(),
                "null thread list prevents a confirmed miss"
            );
        } else {
            assert!(
                candidate
                    .as_ref()
                    .is_some_and(|thread| thread.comments_incomplete),
                "null comment list prevents a confirmed miss"
            );
        }
    }

    #[test]
    fn nullable_comments_map_to_plain_candidate_ids() {
        let data = serde_json::from_value(json!({ "repository": {
            "pullRequest": { "reviewThreads": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [null, {
                    "id": "thread-1",
                    "comments": {
                        "nodes": [null, { "fullDatabaseId": "42" }],
                        "pageInfo": { "hasNextPage": true, "endCursor": "later" }
                    }
                }]
            }}
        }}))
        .expect("valid response");
        let page = project_thread_page(data, 7).expect("domain page");
        assert_eq!(page.threads.len(), 2, "preserve null-thread evidence");
        assert!(
            page.threads.first().is_some_and(Option::is_none),
            "null thread is incomplete evidence"
        );
        let thread = page
            .threads
            .get(1)
            .and_then(Option::as_ref)
            .expect("thread exists");
        assert_eq!(thread.comment_ids, vec!["42"], "drop null comment nodes");
        assert!(thread.comments_truncated, "retain comment truncation");
        assert!(thread.comments_incomplete, "retain null-comment evidence");
    }
    #[test]
    fn null_comment_id_projects_incomplete_evidence() {
        let data = serde_json::from_value(json!({ "repository": {
            "pullRequest": { "reviewThreads": {
                "pageInfo": {"hasNextPage": false, "endCursor": null},
                "nodes": [{
                    "id": "thread",
                    "comments": {
                        "nodes": [{"fullDatabaseId": null}],
                        "pageInfo": {"hasNextPage": false, "endCursor": null}
                    }
                }]
            }}
        }}))
        .expect("valid nullable comment identifier");
        let page = project_thread_page(data, 7).expect("domain page");
        let candidate = page
            .threads
            .first()
            .and_then(Option::as_ref)
            .expect("thread");
        assert!(
            candidate.comment_ids.is_empty(),
            "null ID cannot match a target"
        );
        assert!(
            candidate.comments_incomplete,
            "null ID prevents a confirmed miss"
        );
    }
}
