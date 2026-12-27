//! Read a snapshot through the GraphQL API.
//!
//! One snapshot may need several pages. Every page is a separate counted
//! request, and the read is bound to one revision: if the head moves between
//! pages, or the collection bound is reached, the snapshot says so instead of
//! presenting a partial collection as the whole evidence.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use super::MAX_RECORDS;
use super::classify::{check_run_state, pr_state, status_state};
use super::model::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, IncompleteReason, Snapshot,
};
use super::tokens::Tokens;
use super::wire::{PullRequest, RollupNode, Suite, read_page};
use crate::watch::api::{ApiClient, RequestCounts, Secret};
use crate::watch::auth::TokenProvider;
use crate::watch::clock::Clock;
use crate::watch::http::HttpPort;
use crate::watch::reducer::FetchFailure;
use crate::watch::target::PullRequestTarget;

/// Most pages read for one snapshot: enough for the record bound at the
/// hundred records a page holds.
const MAX_PAGES: usize = 10;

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
        let data = read_page(&self.api, token, self.target, cursor).await?;
        if let Some(rate_limit) = &data.rate_limit {
            self.counts.charge_graphql_points(rate_limit.cost);
        }
        data.repository
            .and_then(|repository| repository.pull_request)
            .ok_or(FetchFailure::AccessDenied)
    }
}

/// A check run's place in its suite: which suite, which check, and the run's
/// identifier, which a rerun's newer run exceeds. GitHub may omit the last;
/// the suite alone still decides whether the run is superseded.
type RunIdentity = (u64, String, Option<u64>);

/// Convert one wire context into a check record, with the identity of a run
/// that a rerun could replace.
fn record(context: Option<RollupNode>) -> (Option<RunIdentity>, CheckRecord) {
    match context {
        Some(RollupNode::CheckRun {
            database_id,
            name,
            status,
            conclusion,
            is_required,
            details_url,
            check_suite,
        }) => {
            let suite_id = check_suite.as_ref().and_then(|suite| suite.database_id);
            let identity = suite_id.map(|suite| (suite, name.clone(), database_id));
            let app = check_suite.and_then(|suite| suite.app);
            let check = CheckRecord {
                name,
                kind: CheckKind::CheckRun,
                state: check_run_state(&status, conclusion.as_deref()),
                url: details_url,
                app_id: app.as_ref().and_then(|integration| integration.database_id),
                app: app.map(|integration| integration.slug),
                is_required,
            };
            (identity, check)
        }
        Some(RollupNode::StatusContext {
            context: status_context,
            state,
            is_required,
            target_url,
        }) => (
            None,
            CheckRecord {
                name: status_context,
                kind: CheckKind::Status,
                state: status_state(&state),
                url: target_url,
                app: None,
                app_id: None,
                is_required,
            },
        ),
        // A context that cannot be read or recognized is evidence of unknown
        // meaning; it must block a passing verdict rather than vanish.
        Some(RollupNode::Other) | None => (
            None,
            CheckRecord {
                name: INACCESSIBLE_CHECK.to_owned(),
                kind: CheckKind::Unreadable,
                state: CheckState::Unknown,
                url: None,
                app: None,
                app_id: None,
                is_required: None,
            },
        ),
    }
}

/// A suite's workflow, and the order of the suite among that workflow's:
/// creation time, then identifier for suites created in the same instant.
type WorkflowOrder = (u64, (DateTime<Utc>, u64));

/// Where `suite` stands among its workflow's suites, if it belongs to one.
fn workflow_order(suite: &Suite) -> Option<WorkflowOrder> {
    let workflow = suite
        .workflow_run
        .as_ref()?
        .workflow
        .as_ref()?
        .database_id?;
    Some((workflow, (suite.created_at?, suite.database_id?)))
}

/// The suites of the commit `page` reads that a newer suite of the same
/// workflow follows, or `None` when the commit has suites the page did not
/// list or could not read, one of which could be the newest.
///
/// GitHub judges a required check by the latest suite of its workflow, so a
/// run in an older suite answers nothing, even when the newer suite has not
/// reported the check yet.
fn superseded_suites(page: &PullRequest) -> Option<HashSet<u64>> {
    let commit = page.commits.nodes.first().and_then(Option::as_ref);
    let Some(suites) = commit.and_then(|node| node.commit.check_suites.as_ref()) else {
        return Some(HashSet::new());
    };
    if suites.total_count > suites.nodes.len() {
        return None;
    }
    let readable: Option<Vec<&Suite>> = suites.nodes.iter().map(Option::as_ref).collect();
    let ordered: Vec<WorkflowOrder> = readable?.into_iter().filter_map(workflow_order).collect();
    let mut latest: HashMap<u64, (DateTime<Utc>, u64)> = HashMap::new();
    for (workflow, order) in &ordered {
        let newest = latest.entry(*workflow).or_insert(*order);
        *newest = (*newest).max(*order);
    }
    let is_superseded = |(workflow, order): &WorkflowOrder| latest.get(workflow) != Some(order);
    Some(
        ordered
            .iter()
            .filter(|suite| is_superseded(suite))
            .map(|(_, (_, id))| *id)
            .collect(),
    )
}

/// `completeness`, unless the suites could not all be listed.
const fn bounded_by_suites(
    completeness: Completeness,
    superseded: Option<&HashSet<u64>>,
) -> Completeness {
    match (completeness, superseded) {
        (Completeness::Complete, None) => {
            Completeness::Incomplete(IncompleteReason::CollectionLimit)
        }
        (previous, _) => previous,
    }
}

/// Drop every check run in a superseded suite, and every run that a newer run
/// of the same check in the same suite replaced, as a rerun does; GitHub
/// requires the newer run, not the older.
fn current_runs(
    read: Vec<(Option<RunIdentity>, CheckRecord)>,
    superseded: &HashSet<u64>,
) -> Vec<CheckRecord> {
    let mut newest: HashMap<(u64, &str), u64> = HashMap::new();
    let numbered = read.iter().filter_map(|(identity, _)| identity.as_ref());
    for (suite, name, run) in numbered.filter_map(|(suite, name, run)| Some((suite, name, (*run)?)))
    {
        let latest = newest.entry((*suite, name.as_str())).or_default();
        *latest = (*latest).max(run);
    }
    let is_current = |identity: &Option<RunIdentity>| {
        identity.as_ref().is_none_or(|(suite, name, run)| {
            !superseded.contains(suite)
                && run.is_none_or(|current_run| {
                    newest
                        .get(&(*suite, name.as_str()))
                        .is_none_or(|latest| current_run >= *latest)
                })
        })
    };
    let current: Vec<bool> = read
        .iter()
        .map(|(identity, _)| is_current(identity))
        .collect();
    read.into_iter()
        .zip(current)
        .filter_map(|((_, check), is_kept)| is_kept.then_some(check))
        .collect()
}

/// What a page leaves the read to do.
enum Step {
    /// The read ends, as complete or as incomplete for a reason.
    End(Completeness),
    /// Another page follows, from this cursor.
    Next(Option<String>),
}

/// Take the contexts of `page` into `read`, and say whether the read goes on.
///
/// A page of another revision, a test merge commit with statuses of its own,
/// a rollup of another commit, or a vanished rollup ends the read incomplete.
fn take(
    page: PullRequest,
    subject: Subject<'_>,
    is_first_page: bool,
    read: &mut Vec<(Option<RunIdentity>, CheckRecord)>,
) -> Result<Step, FetchFailure> {
    let incomplete = |reason| Ok(Step::End(Completeness::Incomplete(reason)));
    if !subject.describes(&page) {
        return incomplete(IncompleteReason::InconsistentRead);
    }
    if has_merge_commit_statuses(&page) {
        return incomplete(IncompleteReason::MergeCommitStatuses);
    }
    let node = page
        .commits
        .nodes
        .into_iter()
        .next()
        .ok_or(FetchFailure::Protocol)?;
    // GitHub hides the commit of a private repository from a token that
    // cannot read its contents.
    let commit = node.ok_or(FetchFailure::AccessDenied)?.commit;
    if commit.oid != subject.head_sha {
        return incomplete(IncompleteReason::StaleRollup);
    }
    let Some(rollup) = commit.status_check_rollup else {
        return Ok(Step::End(without_rollup(is_first_page)));
    };
    read.extend(rollup.contexts.nodes.into_iter().map(record));
    let next = rollup.contexts.page_info;
    Ok(if next.has_next_page {
        Step::Next(next.end_cursor)
    } else {
        Step::End(Completeness::Complete)
    })
}

/// Decide whether the page at `cursor` may be read, after `records` records
/// and the pages whose cursors are in `cursors`.
///
/// Pages are bounded as well as records: an empty page adds no record, and a
/// server could keep offering one. A cursor offered twice leads back to a page
/// already read.
fn admit(
    cursor: Option<String>,
    records: usize,
    cursors: &mut HashSet<String>,
) -> Result<Step, FetchFailure> {
    if records >= MAX_RECORDS || cursors.len() + 1 >= MAX_PAGES {
        return Ok(Step::End(Completeness::Incomplete(
            IncompleteReason::CollectionLimit,
        )));
    }
    // A further page without a cursor cannot be requested.
    let next_cursor = cursor.ok_or(FetchFailure::Protocol)?;
    if !cursors.insert(next_cursor.clone()) {
        return Ok(Step::End(Completeness::Incomplete(
            IncompleteReason::InconsistentRead,
        )));
    }
    Ok(Step::Next(Some(next_cursor)))
}

/// Whether anything has reported on the test merge commit itself.
///
/// GitHub then requires the merge commit's statuses rather than the head's,
/// and this read, which judges the head, cannot answer for them.
fn has_merge_commit_statuses(page: &PullRequest) -> bool {
    page.potential_merge_commit
        .as_ref()
        .is_some_and(|commit| commit.status_check_rollup.is_some())
}

/// The head and base a read began with, which every page must describe.
///
/// A retargeted pull request is as much a new subject as a moved head: the
/// policy of one base must not judge another's checks.
#[derive(Clone, Copy)]
struct Subject<'a> {
    /// Full SHA of the pull request head.
    head_sha: &'a str,
    /// The base branch and its commit.
    base: &'a Base,
}

impl Subject<'_> {
    /// Whether `page` describes this head and base.
    fn describes(self, page: &PullRequest) -> bool {
        page.head_ref_oid == self.head_sha
            && page.base_ref_name == self.base.ref_name
            && page.base_ref_oid == self.base.sha
    }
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
        let token = self.tokens.fresh().await?;
        let first = self.page(&token, None).await?;
        let head_sha = first.head_ref_oid.clone();
        let base = Base {
            ref_name: first.base_ref_name.clone(),
            sha: first.base_ref_oid.clone(),
        };
        let pr_state = pr_state(&first.state).ok_or(FetchFailure::Protocol)?;
        let mut superseded = Some(HashSet::new());
        let mut read = Vec::new();
        let mut page = first;
        let mut is_first_page = true;
        let mut cursors = HashSet::new();
        let completeness = loop {
            let subject = Subject {
                head_sha: &head_sha,
                base: &base,
            };
            // Each page lists the suites anew; one may have begun since the last.
            superseded = superseded
                .zip(superseded_suites(&page))
                .map(|(seen, more)| &seen | &more);
            let step = match take(page, subject, is_first_page, &mut read)? {
                Step::Next(cursor) => admit(cursor, read.len(), &mut cursors)?,
                end @ Step::End(_) => end,
            };
            match step {
                Step::End(found) => break found,
                Step::Next(cursor) => page = self.page(&token, cursor).await?,
            }
            is_first_page = false;
        };
        Ok(Snapshot {
            requirements: None,
            head_sha,
            attempt: None,
            base,
            pr_state,
            checks: current_runs(read, &superseded.clone().unwrap_or_default()),
            jobs: Vec::new(),
            completeness: bounded_by_suites(completeness, superseded.as_ref()),
            observed_at: self.clock.now(),
        })
    }
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
