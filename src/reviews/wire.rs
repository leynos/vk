//! GraphQL wire layer for pull-request review fetching.
//!
//! This submodule holds the transport-facing shapes for the reviews query: the
//! [`GraphQLQuery`] operation, the [`CursorVariables`] implementation that
//! drives pagination, the private envelope structs used to decode the
//! response. This module maps those shapes into the parent module's
//! [`PullRequestReview`] value; the parent owns latest-review selection.

use graphql_client::GraphQLQuery;
use serde::Deserialize;

// `graphql_client` resolves the `DateTime` scalar in `reviews.graphql` to a
// type of the same name in scope of the derive; the shared alias supplies it.
// It is `chrono::DateTime<chrono::Utc>`, so it doubles as the field type for
// `PullRequestReview::submitted_at`.
use super::PullRequestReview;
use crate::api::CursorVariables;
use crate::api::scalars::DateTime;
use crate::missing_resource::PageFailure;
use crate::{GraphQLClient, MissingResource, PageInfo, User, VkError, ref_parser::RepoInfo};

/// Typed `ReviewsQuery` operation: the paginated pull-request review listing.
///
/// The response is decoded into the hand-written [`ReviewData`] via
/// [`GraphQLClient::paginate_operation_as`] rather than the generated
/// `ResponseData` because the schema types `state` as the enum
/// `PullRequestReviewState`, whereas the public [`PullRequestReview::state`] is
/// a `String` that must preserve the wire value verbatim (including any future
/// or unknown state). Decoding into the hand-written struct avoids an
/// enum round-trip while still validating the query at compile time.
///
/// [`GraphQLClient::paginate_operation_as`]: crate::GraphQLClient::paginate_operation_as
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/reviews.graphql",
    variables_derives = "Clone",
    response_derives = "Debug, Clone, PartialEq"
)]
pub struct ReviewsQuery;

impl CursorVariables for reviews_query::Variables {
    fn set_cursor(&mut self, cursor: Option<String>) {
        self.cursor = cursor;
    }
}

/// Public domain representation of a pull-request review returned by GitHub.
///
/// Its [`state`](Self::state) preserves GitHub's wire value verbatim because
/// decoding bypasses the generated `PullRequestReviewState` enum.
#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireReview {
    /// Review body in Markdown.
    pub body: String,
    /// Timestamp when the review was formally submitted.
    ///
    /// This may be `None` when the timestamp is missing or unknown.
    pub submitted_at: Option<DateTime>,
    /// Review state as returned by GitHub, preserved verbatim because the
    /// generated enum is bypassed during decoding.
    pub state: String,
    /// Review author, when GitHub provides one.
    pub author: Option<WireAuthor>,
}

/// Review-author fields in a GraphQL response.
#[derive(Debug, Deserialize, Clone)]
pub(super) struct WireAuthor {
    /// GitHub login.
    pub(super) login: String,
}

impl WireReview {
    /// Project a decoded review into the feature's domain shape.
    pub(super) fn into_domain(self) -> PullRequestReview {
        PullRequestReview {
            body: self.body,
            submitted_at: self.submitted_at,
            state: self.state,
            author: self.author.map(|author| User {
                login: author.login,
            }),
        }
    }
}

/// Envelope for one reviews query response.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewData {
    /// Repository that owns the requested pull request.
    #[serde(deserialize_with = "crate::api::deserialize::present_or_null")]
    pub(super) repository: Option<RepositoryReviews>,
}

/// Repository envelope in a reviews response.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RepositoryReviews {
    /// Pull request whose reviews were requested.
    #[serde(rename = "pullRequest")]
    #[serde(deserialize_with = "crate::api::deserialize::present_or_null")]
    pub(super) pull_request: Option<PullRequestReviews>,
}

/// Pull-request envelope in a reviews response.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PullRequestReviews {
    /// Paginated reviews from the pull request.
    pub(super) reviews: ReviewConnection,
}

/// Paginated reviews decoded into public domain values.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewConnection {
    /// Non-null reviews from this connection page.
    #[serde(default, deserialize_with = "crate::api::deserialize::nullable_nodes")]
    pub(super) nodes: Vec<WireReview>,
    /// Pagination metadata for this reviews page.
    pub(super) page_info: PageInfo,
}

/// Fetch all pages and project their wire reviews into domain values.
pub(super) async fn fetch_reviews(
    client: &GraphQLClient,
    repo: &RepoInfo,
    number: u64,
) -> Result<Vec<PullRequestReview>, VkError> {
    let gql_number = crate::api::scalars::graphql_number(number).ok_or(VkError::InvalidNumber)?;
    let variables = reviews_query::Variables {
        owner: repo.owner.clone(),
        name: repo.name.clone(),
        number: gql_number,
        cursor: None,
    };
    client
        .paginate_operation_as::<ReviewsQuery, ReviewData, WireReview, _, PageFailure>(
            variables,
            None,
            |data: ReviewData| {
                let repository = data.repository.ok_or(MissingResource::Repository)?;
                let pull_request = repository
                    .pull_request
                    .ok_or(MissingResource::PullRequest(number))?;
                let connection = pull_request.reviews;
                Ok((connection.nodes, connection.page_info))
            },
        )
        .await
        .map_err(|error| error.for_pull_request(number))
        .map(|reviews| reviews.into_iter().map(WireReview::into_domain).collect())
}
