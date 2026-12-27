//! GraphQL wire adapter for the branch pull-request lookup.
//!
//! Every transport-facing shape of the lookup lives here: the
//! `#[derive(GraphQLQuery)]` operation, the hand-written response envelopes,
//! the generated-variable construction, and the call into [`GraphQLClient`].
//! Each response is flattened into the parent module's [`PrPage`] before it is
//! returned, so no generated type and no envelope escapes this submodule.

#![cfg_attr(
    test,
    expect(
        clippy::unused_async_trait_impl,
        reason = "automock generates async trait impls that never await"
    )
)]

use crate::{GraphQLClient, MissingResource, PageInfo, VkError};
use graphql_client::GraphQLQuery;
use serde::Deserialize;

use super::{CandidatePr, PrPage};

/// Typed `PrForBranchQuery` operation: the paginated PR-by-branch lookup.
///
/// The response is decoded into the hand-written [`PrForBranchData`] via
/// [`GraphQLClient::run_operation_as`] rather than the generated `ResponseData`
/// so the candidate [`CandidatePr::number`] stays `u64` (the schema types it as
/// `Int`, i.e. `i64`). The query itself is still schema-checked at compile
/// time.
///
/// [`GraphQLClient::run_operation_as`]: crate::GraphQLClient::run_operation_as
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/pr_for_branch.graphql",
    response_derives = "Debug, Clone, PartialEq"
)]
pub(super) struct PrForBranchQuery;

/// GraphQL data returned when looking up pull requests for a branch.
#[derive(Debug, Deserialize)]
struct PrForBranchData {
    /// Repository containing the matching pull requests.
    #[serde(deserialize_with = "crate::api::deserialize::present_or_null")]
    repository: Option<PrForBranchRepository>,
}

/// Repository portion of a branch pull-request lookup response.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrForBranchRepository {
    /// Pull requests matching the branch query.
    pull_requests: PrConnection,
}

/// Connection containing pull requests returned by GitHub.
#[derive(Debug, Deserialize)]
struct PrConnection {
    /// Pull-request nodes in the connection.
    nodes: Vec<PrNode>,
    /// Pagination metadata for this page.
    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
}

/// Pull-request identity and head-repository data.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrNode {
    /// Pull-request number.
    number: u64,
    /// Repository from which the pull request originates, when available.
    head_repository: Option<HeadRepository>,
}

/// Head-repository data for a pull request.
#[derive(Debug, Deserialize)]
struct HeadRepository {
    /// Owner of the head repository.
    owner: Owner,
}

/// GitHub repository-owner information.
#[derive(Debug, Deserialize)]
struct Owner {
    /// GitHub login for the owner.
    login: String,
}

impl PrForBranchData {
    /// Flatten the response envelope into the domain page shape.
    fn into_page(self) -> Result<PrPage, MissingResource> {
        let connection = self
            .repository
            .ok_or(MissingResource::Repository)?
            .pull_requests;
        Ok(PrPage {
            prs: connection
                .nodes
                .into_iter()
                .map(PrNode::into_candidate)
                .collect(),
            page_info: connection.page_info,
        })
    }
}

impl PrNode {
    /// Flatten one wire node into a domain candidate.
    ///
    /// A missing head repository (a pull request from a deleted fork) becomes a
    /// candidate with no head owner, matching the former
    /// [`super::CandidatePr::head_owner_matches`] treatment of null nodes.
    fn into_candidate(self) -> CandidatePr {
        CandidatePr {
            number: self.number,
            head_owner: self.head_repository.map(|head| head.owner.login),
        }
    }
}

/// Parameters for one branch pull-request page request.
#[derive(Debug)]
pub(crate) struct PrPageRequest<'a> {
    /// Repository owner login.
    pub(crate) owner: &'a str,
    /// Repository name.
    pub(crate) name: &'a str,
    /// Head branch name to match.
    pub(crate) branch: &'a str,
    /// Cursor after which to fetch the next page; `None` requests the first.
    pub(crate) after: Option<String>,
}

#[cfg(test)]
use mockall::automock;

/// Fetches one page of branch pull-request candidates.
#[cfg_attr(test, automock)]
#[allow(clippy::ref_option, reason = "automock generates &Option")]
#[expect(
    clippy::elidable_lifetime_names,
    reason = "automock requires explicit lifetime for request struct"
)]
pub(crate) trait PrForBranchFetcher {
    /// Fetch the page of candidates following the request's cursor.
    async fn fetch_pr_page<'a>(&self, request: PrPageRequest<'a>) -> Result<PrPage, VkError>;
}

impl PrForBranchFetcher for GraphQLClient {
    #[expect(
        clippy::elidable_lifetime_names,
        reason = "must match the trait's explicit lifetime for automock"
    )]
    async fn fetch_pr_page<'a>(&self, request: PrPageRequest<'a>) -> Result<PrPage, VkError> {
        let variables = pr_for_branch_query::Variables {
            owner: request.owner.to_string(),
            name: request.name.to_string(),
            head_ref: request.branch.to_string(),
            after: request.after,
        };
        let data: PrForBranchData = self
            .run_operation_as::<PrForBranchQuery, PrForBranchData>(variables)
            .await
            .map_err(|error| MissingResource::Repository.classify(error))?;
        Ok(data.into_page()?)
    }
}

#[cfg(test)]
mod tests;
