//! Utilities for resolving pull requests from the current Git branch.
//!
//! This module provides functions to look up pull requests associated with a
//! branch via the GitHub GraphQL API. Supports disambiguation when multiple
//! forks have PRs with the same branch name by filtering on the head repository
//! owner.
//!
//! The GraphQL operation itself lives in the private [`wire`] submodule, which
//! owns the `graphql_client` codegen item, the response envelopes, and the
//! [`GraphQLClient`] call. The shared `traverse_pages` function drives pagination.
//! This module selects a matching pull request and decides when to stop.

use crate::api::traverse_pages;
use crate::ref_parser::RepoInfo;
use crate::{GraphQLClient, PageInfo, VkError};
use std::ops::ControlFlow;

mod wire;

#[cfg(test)]
pub(crate) use wire::MockPrForBranchFetcher;
use wire::{PrForBranchFetcher, PrPageRequest};

/// One candidate pull request from a page of branch lookup results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CandidatePr {
    /// Pull-request number.
    pub(crate) number: u64,
    /// Login of the head repository owner, when GitHub reports one.
    ///
    /// This is `None` for a pull request whose head repository has been
    /// deleted, which no owner filter can match.
    pub(crate) head_owner: Option<String>,
}

impl CandidatePr {
    /// Check if this candidate's head repository owner matches `owner`,
    /// ignoring ASCII case.
    pub(crate) fn head_owner_matches(&self, owner: &str) -> bool {
        self.head_owner
            .as_deref()
            .is_some_and(|login| login.eq_ignore_ascii_case(owner))
    }
}

/// One page of branch pull-request candidates and its pagination metadata.
#[derive(Debug, Clone)]
pub(crate) struct PrPage {
    /// Candidates on this page, in the order GitHub returned them.
    pub(crate) prs: Vec<CandidatePr>,
    /// Pagination metadata for this page.
    pub(crate) page_info: PageInfo,
}

/// Look up the pull request number for a branch via the GitHub API.
///
/// Queries for open or merged PRs with the given branch as the head ref. When
/// `head_owner` is provided, filters results to match the head repository owner,
/// disambiguating between multiple forks with the same branch name.
///
/// # Arguments
///
/// * `client` - The GraphQL client for API requests
/// * `repo` - The target repository (where the PR is opened against)
/// * `branch` - The head branch name to search for
/// * `head_owner` - Optional owner of the head repository (the fork owner). When
///   `None`, returns the first matching PR without filtering.
///
/// # Errors
///
/// Returns [`crate::MissingResource::Branch`] if no PR exists for the branch (or no PR
/// matches the specified head owner), or propagates API errors from the
/// underlying request.
///
/// # Example
///
/// ```ignore
/// use crate::{GraphQLClient, VkError};
/// use crate::ref_parser::RepoInfo;
/// use crate::branch_pr::fetch_pr_for_branch;
///
/// async fn demo(client: &GraphQLClient) -> Result<(), VkError> {
///     let repo = RepoInfo {
///         owner: "upstream".into(),
///         name: "project".into(),
///     };
///     let pr_number = fetch_pr_for_branch(
///         client,
///         &repo,
///         "feature-branch",
///         Some("fork-owner"),
///     ).await?;
///     println!("Found PR #{pr_number}");
///     Ok(())
/// }
/// ```
pub async fn fetch_pr_for_branch(
    client: &GraphQLClient,
    repo: &RepoInfo,
    branch: &str,
    head_owner: Option<&str>,
) -> Result<u64, VkError> {
    find_pr_number(client, repo, branch, head_owner).await
}

/// Select the first eligible candidate from one page in GitHub order.
fn select_candidate(prs: &[CandidatePr], head_owner: Option<&str>) -> Option<u64> {
    head_owner
        .map_or_else(
            || prs.first(),
            |owner| prs.iter().find(|pr| pr.head_owner_matches(owner)),
        )
        .map(|pr| pr.number)
}

/// Page through branch pull-request candidates until one matches.
///
/// The shared traversal owns the page bound, cursor validation, and cycle
/// detection; a match stops before another cursor is inspected or requested.
pub(crate) async fn find_pr_number(
    fetcher: &impl PrForBranchFetcher,
    repo: &RepoInfo,
    branch: &str,
    head_owner: Option<&str>,
) -> Result<u64, VkError> {
    let found: Option<u64> = traverse_pages(
        None,
        |after| async {
            let page = fetcher
                .fetch_pr_page(PrPageRequest {
                    owner: &repo.owner,
                    name: &repo.name,
                    branch,
                    after,
                })
                .await?;
            Ok::<_, VkError>((page.prs, page.page_info))
        },
        |prs| {
            select_candidate(&prs, head_owner).map_or(ControlFlow::Continue(()), ControlFlow::Break)
        },
    )
    .await?;
    found.ok_or_else(|| crate::MissingResource::Branch(branch.into()).into())
}

#[cfg(test)]
mod tests;
