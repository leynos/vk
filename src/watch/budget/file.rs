//! The production budget: admission against the shared ledger file.

use std::cell::Cell;
use std::time::Duration;

use chrono::{DateTime, Utc};

use super::model::{Allowance, Lease, LeaseReceipt, Observed, Policy};
use super::store::LedgerStore;
use super::{
    Account, Admission, Bucket, Budget, Deferral, DeferralReason, Family, RateReport, Reservation,
};
use crate::watch::clock::Clock;
use crate::watch::http::REQUEST_TIMEOUT;
use crate::watch::telemetry;

/// Most requests in flight at once against one allowance.
const MAX_IN_FLIGHT: usize = 4;
/// Margin after the request deadline before a reservation is presumed
/// abandoned.
const LEASE_MARGIN: Duration = Duration::from_secs(15);
/// Times a request waits for others in flight before it is deferred.
const BUSY_ATTEMPTS: u32 = 8;
/// Shortest wait for a request in flight.
const BUSY_PAUSE_MIN: Duration = Duration::from_millis(100);
/// Longest wait for a request in flight.
const BUSY_PAUSE_MAX: Duration = Duration::from_millis(400);

/// Allowance that watch never spends, by API family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reserves {
    /// REST calls kept back.
    pub(crate) rest: u32,
    /// GraphQL points kept back.
    pub(crate) graphql: u32,
}

/// Admits requests against the ledger file for one API host and App.
pub(crate) struct FileBudget<'a, C> {
    /// Where the ledger lives.
    store: LedgerStore,
    /// Time source.
    clock: &'a C,
    /// API host and App the allowances belong to; the prefix of every key.
    owner: String,
    /// Allowance kept back.
    reserves: Reserves,
    /// Counter that makes this process's reservations distinct.
    next_lease: Cell<u64>,
}

impl<'a, C: Clock> FileBudget<'a, C> {
    /// Budget for requests to `api_host` made as `app_id`.
    pub(crate) fn new(
        store: LedgerStore,
        clock: &'a C,
        (api_host, app_id): (&str, &str),
        reserves: Reserves,
    ) -> Self {
        Self {
            store,
            clock,
            owner: format!("{api_host}|{app_id}"),
            reserves,
            next_lease: Cell::new(0),
        }
    }

    /// Where the ledger lives.
    pub(super) const fn store(&self) -> &LedgerStore {
        &self.store
    }

    /// Current wall-clock time.
    pub(super) fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// Ledger key of an installation of this App on this host.
    pub(super) fn installation_key(&self, installation_id: u64) -> String {
        format!("{}|{installation_id}", self.owner)
    }

    /// Ledger key of `bucket`.
    fn key(&self, bucket: Bucket) -> String {
        let account = match bucket.account {
            Account::App => "app".to_owned(),
            Account::Installation(id) => id.to_string(),
        };
        let family = match bucket.family {
            Family::Rest => "rest",
            Family::Graphql => "graphql",
        };
        format!("{}|{account}|{family}", self.owner)
    }

    /// Admission limits for `family`.
    const fn policy(&self, family: Family) -> Policy {
        Policy {
            reserve: match family {
                Family::Rest => self.reserves.rest,
                Family::Graphql => self.reserves.graphql,
            },
            max_in_flight: MAX_IN_FLIGHT,
        }
    }

    /// Start with one unit until the ledger supplies an operation estimate.
    fn lease(&self, now: DateTime<Utc>) -> Lease {
        let sequence = self.next_lease.get();
        self.next_lease.set(sequence.wrapping_add(1));
        Lease {
            id: format!("{}-{sequence}", std::process::id()),
            cost: 1,
            expires_at: now + REQUEST_TIMEOUT + LEASE_MARGIN,
        }
    }

    /// Ask the ledger once.
    fn try_reserve(&self, bucket: Bucket) -> Result<Reservation, Deferral> {
        let now = self.clock.now();
        let key = self.key(bucket);
        let mut lease = self.lease(now);
        let lease_id = lease.id.clone();
        let mut reserved_cost = lease.cost;
        let mut charged_window = None;
        let policy = self.policy(bucket.family);
        let admitted = self.store.update(|ledger| {
            ledger.prune(now);
            let allowance = ledger.allowances.entry(key.clone()).or_default();
            if bucket.family == Family::Graphql {
                lease.cost = allowance.estimated_points.unwrap_or(1).max(1);
            }
            // A probe admitted before a balance exists cannot pay at expiry.
            // The window also identifies whether a later reset erased the
            // estimate before the response was reconciled.
            reserved_cost = if allowance.remaining.is_some() {
                charged_window = allowance.reset_at;
                lease.cost
            } else {
                0
            };
            allowance.admit(lease, now, policy)
        });
        match admitted {
            Ok(Ok(())) => Ok(Reservation {
                key,
                lease_id,
                reserved_cost,
                charged_window,
            }),
            Ok(Err(refused)) => Err(refused),
            Err(error) => {
                // Without the ledger this process cannot know what others
                // have spent, so it sends nothing.
                tracing::warn!(%error, "quota ledger unavailable; request deferred");
                Err(Deferral {
                    reason: DeferralReason::LedgerUnavailable,
                    until: None,
                })
            }
        }
    }

    /// Ask the ledger, waiting briefly while other requests are in flight.
    async fn reserve_when_free(&self, bucket: Bucket) -> Result<Reservation, Deferral> {
        let mut attempts = 0;
        loop {
            match self.try_reserve(bucket) {
                Err(deferral)
                    if deferral.reason == DeferralReason::Busy && attempts < BUSY_ATTEMPTS =>
                {
                    attempts += 1;
                    telemetry::record_busy_wait(attempts);
                    let pause = self.clock.jitter(BUSY_PAUSE_MIN, BUSY_PAUSE_MAX);
                    self.clock.sleep(pause).await;
                }
                outcome => return outcome,
            }
        }
    }
}

/// Convert what a response reported into ledger terms at `now`.
fn observed(report: &RateReport, now: DateTime<Utc>) -> Observed {
    Observed {
        points: report.points,
        limit: report.limit,
        remaining: report.remaining,
        reset_at: report.reset_at,
        cooldown_until: report.cooldown_until(now),
    }
}

impl<C: Clock> Budget for FileBudget<'_, C> {
    fn reserve(&self, bucket: Bucket) -> Admission<'_> {
        Box::pin(self.reserve_when_free(bucket))
    }

    /// When the ledger cannot be updated, the failure is logged at `warn`
    /// and the reservation stays in the ledger, to be charged as spent when
    /// its lease expires: the safe reading of an unknown outcome.
    fn settle(&self, reservation: Reservation, report: Option<&RateReport>) {
        let now = self.clock.now();
        let observed = report.map(|report| observed(report, now));
        let settled = self.store.update(|ledger| {
            ledger
                .allowances
                .entry(reservation.key.clone())
                .or_insert_with(Allowance::default)
                .settle(
                    &LeaseReceipt {
                        id: &reservation.lease_id,
                        cost: reservation.reserved_cost,
                        charged_window: reservation.charged_window,
                    },
                    observed.as_ref(),
                    now,
                );
        });
        if observed
            .as_ref()
            .is_some_and(|seen| seen.cooldown_until.is_some())
        {
            telemetry::record_cooldown(settled.is_ok());
        }
        if let Err(error) = settled {
            // The reservation stays in the ledger and is charged when it
            // expires, which is the safe reading of an unknown outcome.
            tracing::warn!(%error, "quota ledger unavailable; reservation left to expire");
        }
    }
}

#[cfg(test)]
#[path = "file_tests.rs"]
mod tests;
