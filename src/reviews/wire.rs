//! GraphQL wire layer for pull-request review fetching.
//!
//! This submodule holds the transport-facing shapes for the reviews query: the
//! [`GraphQLQuery`] operation, the [`CursorVariables`] implementation that
//! drives pagination, the private envelope structs used to decode the
//! response, and the public [`PullRequestReview`] domain type those envelopes
//! populate. Keeping the wire shapes here isolates the generated-type-adjacent
//! decoding from the collating behaviour in the parent module.

use graphql_client::GraphQLQuery;
use serde::Deserialize;
use std::fmt;

// `graphql_client` resolves the `DateTime` scalar in `reviews.graphql` to a
// type of the same name in scope of the derive; the shared alias supplies it.
// It is `chrono::DateTime<chrono::Utc>`, so it doubles as the field type for
// `PullRequestReview::submitted_at`.
use crate::api::CursorVariables;
use crate::api::scalars::DateTime;
use crate::{PageInfo, User};

/// Typed `ReviewsQuery` operation: the paginated pull-request review listing.
///
/// The response is decoded into the hand-written [`ReviewData`] via
/// [`paginate_operation_as`](crate::api::paginate_operation_as) rather than the generated
/// `ResponseData` because the schema types `state` as the enum
/// `PullRequestReviewState`, whereas the public [`PullRequestReview::state`]
/// preserves future or unknown states verbatim. Decoding into the hand-written
/// struct avoids an enum round-trip while still validating the query at
/// compile time.
///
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
/// Its [`state`](Self::state) classifies known states while preserving unknown
/// GitHub values verbatim because decoding bypasses the generated enum.
#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReview {
    /// Review body in Markdown.
    pub body: String,
    /// Timestamp when the review was formally submitted.
    ///
    /// This may be `None` when the timestamp is missing or unknown.
    pub submitted_at: Option<DateTime>,
    /// Review state classified without losing unknown GitHub spellings.
    pub state: ReviewState,
    /// Review author, when GitHub provides one.
    pub author: Option<User>,
}

/// A GitHub review state, retaining future wire values without data loss.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "String")]
pub enum ReviewState {
    /// Review was approved.
    Approved,
    /// Changes were requested.
    ChangesRequested,
    /// Review contains comments without an approval verdict.
    Commented,
    /// Review has not been submitted.
    Pending,
    /// Review was dismissed.
    Dismissed,
    /// A state unknown to this version of vk.
    Other(String),
}

impl From<String> for ReviewState {
    fn from(value: String) -> Self {
        match value.as_str() {
            "APPROVED" => Self::Approved,
            "CHANGES_REQUESTED" => Self::ChangesRequested,
            "COMMENTED" => Self::Commented,
            "PENDING" => Self::Pending,
            "DISMISSED" => Self::Dismissed,
            _ => Self::Other(value),
        }
    }
}

impl From<&str> for ReviewState {
    fn from(value: &str) -> Self {
        Self::from(value.to_owned())
    }
}

impl ReviewState {
    /// Return the unchanged GitHub spelling for JSON and text presentation.
    ///
    /// For example, `Approved` yields `APPROVED`, while `Other` yields its
    /// original wire value.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Approved => "APPROVED",
            Self::ChangesRequested => "CHANGES_REQUESTED",
            Self::Commented => "COMMENTED",
            Self::Pending => "PENDING",
            Self::Dismissed => "DISMISSED",
            Self::Other(value) => value,
        }
    }
}

impl fmt::Display for ReviewState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(formatter)
    }
}

/// Envelope for one reviews query response.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewData {
    /// Repository that owns the requested pull request.
    pub(super) repository: RepositoryReviews,
}

/// Repository envelope in a reviews response.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RepositoryReviews {
    /// Pull request whose reviews were requested.
    #[serde(rename = "pullRequest")]
    pub(super) pull_request: PullRequestReviews,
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
    pub(super) nodes: Vec<PullRequestReview>,
    /// Pagination metadata for this reviews page.
    pub(super) page_info: PageInfo,
}
