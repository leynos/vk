//! Required checks: `--required`.
//!
//! A pull request's base branch can demand that named checks pass before a
//! merge. This module establishes that set ([`read`]) and picks out of what
//! was observed the records that answer it ([`select`]). A requirement
//! nothing has reported yet is evidence too: it is pending, so a missing
//! workflow can never read as success.
//!
//! [`RequiredSnapshots`] wraps another snapshot source and replaces the
//! checks of each snapshot with that selection. The reducer is unchanged: it
//! decides on whatever a snapshot holds.

mod read;
mod select;

use std::cell::RefCell;
use std::time::Duration;

pub(crate) use read::{Branch, read};
pub(crate) use select::select;

use super::api::ApiClient;
use super::auth::TokenProvider;
use super::clock::Clock;
use super::http::HttpPort;
use super::reducer::FetchFailure;
pub(crate) use super::snapshot::Requirement;
use super::snapshot::{Base, Completeness, PrState, Snapshot, SnapshotSource, Tokens};
use super::target::PullRequestTarget;
use super::verdict::{Evaluation, evaluate};

/// How long a policy that was read is used while the checks are pending.
const MAX_POLICY_AGE: Duration = Duration::from_secs(300);

/// A policy that was read, and what it was read for.
struct Known {
    /// Base the policy applies to.
    base: Base,
    /// The requirements, never empty.
    requirements: Vec<Requirement>,
    /// When it was read, on the observation's clock.
    read_at: Duration,
}

/// Reads snapshots whose checks are the required ones.
pub(crate) struct RequiredSnapshots<'a, S, H, C, P> {
    /// Source of everything observed on the pull request.
    observed: S,
    /// Pull request whose base branch sets the policy.
    target: &'a PullRequestTarget,
    /// Authenticated request builder.
    api: ApiClient<'a, H>,
    /// Time source.
    clock: &'a C,
    /// Installation token, renewed before it expires.
    tokens: &'a Tokens<'a, C, P>,
    /// The policy last read.
    known: RefCell<Option<Known>>,
}

impl<'a, S, H, C, P> RequiredSnapshots<'a, S, H, C, P>
where
    H: HttpPort,
    C: Clock,
    P: TokenProvider,
{
    /// Select required checks out of what `observed` reads.
    pub(crate) const fn new(
        observed: S,
        target: &'a PullRequestTarget,
        api: ApiClient<'a, H>,
        tokens: &'a Tokens<'a, C, P>,
    ) -> Self {
        Self {
            observed,
            target,
            api,
            clock: tokens.clock(),
            tokens,
            known: RefCell::new(None),
        }
    }

    /// The policy last read, if it is for `base` and recent.
    fn remembered(&self, base: &Base) -> Option<Vec<Requirement>> {
        let known = self.known.borrow();
        let known = known.as_ref()?;
        let age = self.clock.elapsed().saturating_sub(known.read_at);
        (known.base == *base && age < MAX_POLICY_AGE).then(|| known.requirements.clone())
    }

    /// Read the policy for `base` from GitHub and remember it.
    async fn refreshed(&self, base: &Base) -> Result<Vec<Requirement>, FetchFailure> {
        let token = self.tokens.fresh().await?;
        let requirements = read(
            &self.api,
            &token,
            Branch {
                target: self.target,
                name: &base.ref_name,
            },
            self.clock,
        )
        .await?;
        if requirements.is_empty() {
            return Err(FetchFailure::NoRequiredChecks);
        }
        *self.known.borrow_mut() = Some(Known {
            base: base.clone(),
            requirements: requirements.clone(),
            read_at: self.clock.elapsed(),
        });
        Ok(requirements)
    }
}

impl<S, H, C, P> SnapshotSource for RequiredSnapshots<'_, S, H, C, P>
where
    S: SnapshotSource,
    H: HttpPort,
    C: Clock,
    P: TokenProvider,
{
    async fn fetch(&self) -> Result<Snapshot, FetchFailure> {
        let mut snapshot = self.observed.fetch().await?;
        if snapshot.completeness != Completeness::Complete {
            // A partial read can support no verdict and may name the wrong
            // base, so no policy is chosen for it; the reducer reads again.
            return Ok(snapshot);
        }
        // A merged or closed pull request is held to the policy too: the
        // reducer still gives a verdict on checks that have finished, and a
        // verdict called required must not rest on every observed check. A
        // base branch that is gone cannot be read, which ends the watch as
        // an unavailable policy rather than a guess.
        let remembered = self.remembered(&snapshot.base);
        let was_remembered = remembered.is_some();
        let mut requirements = match remembered {
            Some(requirements) => requirements,
            None => self.refreshed(&snapshot.base).await?,
        };
        let mut checks = select(&requirements, &snapshot.checks);
        let may_end_the_watch =
            evaluate(&checks) != Evaluation::Pending || snapshot.pr_state != PrState::Open;
        if was_remembered && may_end_the_watch {
            // A verdict or a stop may follow this snapshot, and either must
            // rest on the policy as it is now, not as it was minutes ago.
            requirements = self.refreshed(&snapshot.base).await?;
            checks = select(&requirements, &snapshot.checks);
        }
        snapshot.checks = checks;
        requirements.sort();
        snapshot.requirements = Some(requirements);
        Ok(snapshot)
    }
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;
