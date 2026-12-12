//! Read a snapshot through the GraphQL API.
//!
//! One snapshot may need several pages. Every page is a separate counted
//! request, and the read is bound to one revision: if the head moves between
//! pages, or the collection bound is reached, the snapshot says so instead of
//! presenting a partial collection as the whole evidence.

use graphql_client::GraphQLQuery;
use http::Response;
use hyper::body::Bytes;

use super::MAX_RECORDS;
use super::classify::{check_run_state, pr_state, status_state};
use super::model::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, IncompleteReason, Snapshot,
};
use super::response::usable;
use super::tokens::Tokens;
use super::wire::{Data, Envelope, PullRequest, RollupNode, WatchPrChecks, watch_pr_checks};
use crate::watch::api::{ApiClient, ApiError, RequestCounts, Secret};
use crate::watch::auth::TokenProvider;
use crate::watch::clock::Clock;
use crate::watch::http::HttpPort;
use crate::watch::reducer::FetchFailure;
use crate::watch::target::PullRequestTarget;

/// Name shown for a context the credential cannot read.
pub(crate) const INACCESSIBLE_CHECK: &str = "(inaccessible check)";

/// Supplies snapshots of the watch target.
pub(crate) trait SnapshotSource {
    /// Read one snapshot.
    async fn fetch(&self) -> Result<Snapshot, FetchFailure>;
}

/// Reads snapshots of one pull request through GraphQL.
pub(crate) struct GraphqlSnapshots<'a, H, C, P> {
    /// Pull request to read.
    pub(crate) target: &'a PullRequestTarget,
    /// Authenticated request builder.
    pub(crate) api: ApiClient<'a, H>,
    /// Request counters, charged with GraphQL point costs.
    pub(crate) counts: &'a RequestCounts,
    /// Time source.
    pub(crate) clock: &'a C,
    /// Installation token, renewed before it expires.
    pub(crate) tokens: &'a Tokens<'a, C, P>,
}

impl<H: HttpPort, C: Clock, P: TokenProvider> GraphqlSnapshots<'_, H, C, P> {
    /// Fetch one page of contexts.
    async fn page(
        &self,
        token: &Secret,
        cursor: Option<String>,
    ) -> Result<PullRequest, FetchFailure> {
        let variables = watch_pr_checks::Variables {
            owner: self.target.owner.clone(),
            name: self.target.repo.clone(),
            number: i64::try_from(self.target.number).map_err(|_| FetchFailure::Protocol)?,
            cursor,
        };
        let body = serde_json::to_value(WatchPrChecks::build_query(variables))
            .map_err(|_| FetchFailure::Protocol)?;
        let response = self.api.graphql(token, &body).await;
        let data = decode(response)?;
        if let Some(rate_limit) = &data.rate_limit {
            self.counts.charge_graphql_points(rate_limit.cost);
        }
        data.repository
            .and_then(|repository| repository.pull_request)
            .ok_or(FetchFailure::AccessDenied)
    }
}

/// Classify a transport result and decode the response data.
fn decode(response: Result<Response<Bytes>, ApiError>) -> Result<Data, FetchFailure> {
    let response = usable(response)?;
    let envelope: Envelope = serde_json::from_slice(response.body()).map_err(|error| {
        tracing::debug!(%error, "the checks response did not have the expected shape");
        FetchFailure::Protocol
    })?;
    let has_error_kind = |kind: &str| {
        envelope
            .errors
            .iter()
            .any(|error| error.kind.as_deref() == Some(kind))
    };
    if has_error_kind("RATE_LIMITED") {
        return Err(FetchFailure::Transient);
    }
    if has_error_kind("NOT_FOUND") || has_error_kind("FORBIDDEN") {
        return Err(FetchFailure::AccessDenied);
    }
    // Any other error means GitHub could not answer the whole query. Partial
    // data must not be mistaken for the full evidence.
    if !envelope.errors.is_empty() {
        tracing::debug!(errors = ?envelope.errors, "GitHub could not answer the checks query");
        return Err(FetchFailure::Protocol);
    }
    envelope.data.ok_or(FetchFailure::Protocol)
}

/// Convert one wire context into a check record.
fn record(context: Option<RollupNode>) -> CheckRecord {
    match context {
        Some(RollupNode::CheckRun {
            name,
            status,
            conclusion,
            is_required,
            details_url,
            check_suite,
        }) => {
            let app = check_suite.and_then(|suite| suite.app);
            CheckRecord {
                name,
                kind: CheckKind::CheckRun,
                state: check_run_state(&status, conclusion.as_deref()),
                url: details_url,
                app_id: app.as_ref().and_then(|app| app.database_id),
                app: app.map(|app| app.slug),
                is_required,
            }
        }
        Some(RollupNode::StatusContext {
            context,
            state,
            is_required,
            target_url,
        }) => CheckRecord {
            name: context,
            kind: CheckKind::Status,
            state: status_state(&state),
            url: target_url,
            app: None,
            app_id: None,
            is_required,
        },
        // A context that cannot be read or recognized is evidence of unknown
        // meaning; it must block a passing verdict rather than vanish.
        Some(RollupNode::Other) | None => CheckRecord {
            name: INACCESSIBLE_CHECK.to_owned(),
            kind: CheckKind::CheckRun,
            state: CheckState::Unknown,
            url: None,
            app: None,
            app_id: None,
            is_required: None,
        },
    }
}

/// Whether `page` describes the head and base the read began with.
///
/// A retargeted pull request is as much a new subject as a moved head: the
/// policy of one base must not judge another's checks.
fn is_same_subject(page: &PullRequest, head_sha: &str, base: &Base) -> bool {
    page.head_ref_oid == head_sha
        && page.base_ref_name == base.ref_name
        && page.base_ref_oid == base.sha
}

/// What a page without a rollup says about the read.
///
/// On the first page nothing has reported yet, and no checks is the whole
/// evidence. On a later page the rollup that was being read has gone, so
/// the checks gathered so far are not all of it.
const fn without_rollup(is_first_page: bool) -> Completeness {
    if is_first_page {
        Completeness::Complete
    } else {
        Completeness::Incomplete(IncompleteReason::InconsistentRead)
    }
}

impl<H: HttpPort, C: Clock, P: TokenProvider> SnapshotSource for GraphqlSnapshots<'_, H, C, P> {
    async fn fetch(&self) -> Result<Snapshot, FetchFailure> {
        let token = self.tokens.current().await?;
        let first = self.page(&token, None).await?;
        let head_sha = first.head_ref_oid.clone();
        let base = Base {
            ref_name: first.base_ref_name.clone(),
            sha: first.base_ref_oid.clone(),
        };
        let pr_state = pr_state(&first.state).ok_or(FetchFailure::Protocol)?;
        let mut checks = Vec::new();
        let mut completeness = Completeness::Complete;
        let mut page = first;
        let mut is_first_page = true;
        loop {
            if !is_same_subject(&page, &head_sha, &base) {
                completeness = Completeness::Incomplete(IncompleteReason::InconsistentRead);
                break;
            }
            let Some(node) = page.commits.nodes.into_iter().next() else {
                return Err(FetchFailure::Protocol);
            };
            // GitHub hides the commit of a private repository from a token
            // that cannot read its contents.
            let commit = node.ok_or(FetchFailure::AccessDenied)?.commit;
            if commit.oid != head_sha {
                completeness = Completeness::Incomplete(IncompleteReason::StaleRollup);
                break;
            }
            let Some(rollup) = commit.status_check_rollup else {
                completeness = without_rollup(is_first_page);
                break;
            };
            checks.extend(rollup.contexts.nodes.into_iter().map(record));
            let next = rollup.contexts.page_info;
            if !next.has_next_page {
                break;
            }
            if checks.len() >= MAX_RECORDS {
                completeness = Completeness::Incomplete(IncompleteReason::CollectionLimit);
                break;
            }
            // A further page without a cursor cannot be requested.
            let cursor = next.end_cursor.ok_or(FetchFailure::Protocol)?;
            page = self.page(&token, Some(cursor)).await?;
            is_first_page = false;
        }
        Ok(Snapshot {
            requirements: None,
            head_sha,
            attempt: None,
            base,
            pr_state,
            checks,
            jobs: Vec::new(),
            completeness,
            observed_at: self.clock.now(),
        })
    }
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
