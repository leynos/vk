//! Read a snapshot through the GraphQL API.
//!
//! One snapshot may need several pages. Every page is a separate counted
//! request, and the read is bound to one revision: if the head moves between
//! pages, or the collection bound is reached, the snapshot says so instead of
//! presenting a partial collection as the whole evidence.

use std::cell::RefCell;

use chrono::Duration as ChronoDuration;
use graphql_client::GraphQLQuery;
use http::{Response, StatusCode};
use hyper::body::Bytes;

use super::classify::{check_run_state, pr_state, status_state};
use super::model::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, IncompleteReason, Snapshot,
};
use super::wire::{Data, Envelope, PullRequest, RollupNode, WatchPrChecks, watch_pr_checks};
use crate::watch::api::{ApiClient, ApiError, RequestCounts};
use crate::watch::auth::{InstallationCredential, TokenProvider};
use crate::watch::clock::Clock;
use crate::watch::http::{HttpError, HttpPort};
use crate::watch::reducer::FetchFailure;
use crate::watch::target::PullRequestTarget;

/// Most check records collected for one snapshot.
const MAX_RECORDS: usize = 1000;
/// Name shown for a context the credential cannot read.
const INACCESSIBLE_CHECK: &str = "(inaccessible check)";
/// Minutes before expiry at which the token is renewed.
const RENEWAL_MARGIN_MINUTES: i64 = 5;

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
    /// Renews the installation token before it expires.
    pub(crate) provider: &'a P,
    /// Current installation token.
    pub(crate) credential: RefCell<InstallationCredential>,
}

impl<H: HttpPort, C: Clock, P: TokenProvider> GraphqlSnapshots<'_, H, C, P> {
    /// Renew the installation token when it is close to expiry.
    ///
    /// Renewal never extends the watch deadline; it only keeps reads
    /// authenticated across a long observation.
    async fn renew_if_due(&self) -> Result<(), FetchFailure> {
        let renew_at =
            self.credential.borrow().expires_at - ChronoDuration::minutes(RENEWAL_MARGIN_MINUTES);
        if self.clock.now() < renew_at {
            return Ok(());
        }
        let renewed = self
            .provider
            .installation_token(self.target)
            .await
            .map_err(|error| {
                if error.is_retryable() {
                    FetchFailure::Transient
                } else {
                    FetchFailure::AccessDenied
                }
            })?;
        self.credential.replace(renewed);
        Ok(())
    }

    /// Fetch one page of contexts.
    async fn page(&self, cursor: Option<String>) -> Result<PullRequest, FetchFailure> {
        let variables = watch_pr_checks::Variables {
            owner: self.target.owner.clone(),
            name: self.target.repo.clone(),
            number: i64::try_from(self.target.number).map_err(|_| FetchFailure::Protocol)?,
            cursor,
        };
        let body = serde_json::to_value(WatchPrChecks::build_query(variables))
            .map_err(|_| FetchFailure::Protocol)?;
        let token = self.credential.borrow().token.clone();
        let response = self.api.graphql(&token, &body).await;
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
    let response = response.map_err(|error| match error {
        ApiError::Http(HttpError::Timeout | HttpError::Transport) => FetchFailure::Transient,
        ApiError::Http(HttpError::BodyTooLarge) | ApiError::InvalidRequest => {
            FetchFailure::Protocol
        }
    })?;
    match response.status() {
        StatusCode::OK => {}
        status if is_rate_limited(&response) || status.is_server_error() => {
            return Err(FetchFailure::Transient);
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
            return Err(FetchFailure::AccessDenied);
        }
        _ => return Err(FetchFailure::Protocol),
    }
    let envelope: Envelope =
        serde_json::from_slice(response.body()).map_err(|_| FetchFailure::Protocol)?;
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
        return Err(FetchFailure::Protocol);
    }
    envelope.data.ok_or(FetchFailure::Protocol)
}

/// Return true for a primary or secondary rate-limit response.
fn is_rate_limited(response: &Response<Bytes>) -> bool {
    let is_exhausted = response
        .headers()
        .get("x-ratelimit-remaining")
        .is_some_and(|remaining| remaining == "0");
    let is_limit_status = matches!(
        response.status(),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    );
    is_limit_status && (is_exhausted || response.headers().contains_key("retry-after"))
}

/// Convert one wire context into a check record.
fn record(context: Option<RollupNode>) -> CheckRecord {
    match context {
        Some(RollupNode::CheckRun {
            name,
            status,
            conclusion,
            details_url,
            check_suite,
        }) => CheckRecord {
            name,
            kind: CheckKind::CheckRun,
            state: check_run_state(&status, conclusion.as_deref()),
            url: details_url,
            app: check_suite.and_then(|suite| suite.app).map(|app| app.slug),
        },
        Some(RollupNode::StatusContext {
            context,
            state,
            target_url,
        }) => CheckRecord {
            name: context,
            kind: CheckKind::Status,
            state: status_state(&state),
            url: target_url,
            app: None,
        },
        // A context that cannot be read or recognized is evidence of unknown
        // meaning; it must block a passing verdict rather than vanish.
        Some(RollupNode::Other) | None => CheckRecord {
            name: INACCESSIBLE_CHECK.to_owned(),
            kind: CheckKind::CheckRun,
            state: CheckState::Unknown,
            url: None,
            app: None,
        },
    }
}

impl<H: HttpPort, C: Clock, P: TokenProvider> SnapshotSource for GraphqlSnapshots<'_, H, C, P> {
    async fn fetch(&self) -> Result<Snapshot, FetchFailure> {
        self.renew_if_due().await?;
        let first = self.page(None).await?;
        let head_sha = first.head_ref_oid.clone();
        let base = Base {
            ref_name: first.base_ref_name.clone(),
            sha: first.base_ref_oid.clone(),
        };
        let pr_state = pr_state(&first.state).ok_or(FetchFailure::Protocol)?;
        let mut checks = Vec::new();
        let mut completeness = Completeness::Complete;
        let mut page = first;
        loop {
            if page.head_ref_oid != head_sha {
                completeness = Completeness::Incomplete(IncompleteReason::InconsistentRead);
                break;
            }
            let Some(commit) = page
                .commits
                .nodes
                .into_iter()
                .next()
                .map(|node| node.commit)
            else {
                return Err(FetchFailure::Protocol);
            };
            if commit.oid != head_sha {
                completeness = Completeness::Incomplete(IncompleteReason::StaleRollup);
                break;
            }
            let Some(rollup) = commit.status_check_rollup else {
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
            page = self.page(Some(cursor)).await?;
        }
        Ok(Snapshot {
            head_sha,
            base,
            pr_state,
            checks,
            completeness,
            observed_at: self.clock.now(),
        })
    }
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
