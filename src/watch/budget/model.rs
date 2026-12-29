//! The quota ledger and its admission rules, as pure data and functions.
//!
//! An [`Allowance`] is what this host believes about one GitHub rate-limit
//! bucket: the lowest remaining count seen in the current reset window,
//! reservations for requests in flight, and any cooldown GitHub imposed. It
//! is a cooperative estimate shared by `vk` processes, not a copy of
//! GitHub's counter, so every rule here errs towards spending less.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Format version of the ledger file.
pub(crate) const LEDGER_VERSION: u32 = 1;

/// Limits applied when a request asks to be admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Policy {
    /// Allowance that watch never spends, left for other uses of the App.
    pub(crate) reserve: u32,
    /// Most requests in flight at once against one allowance.
    pub(crate) max_in_flight: usize,
}

/// A reservation for one request that has not been settled yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Lease {
    /// Identifies the reservation to the process that made it.
    pub(crate) id: String,
    /// Units reserved.
    pub(crate) cost: u32,
    /// When the reservation is presumed abandoned.
    pub(crate) expires_at: DateTime<Utc>,
}

/// A completed lease and its original admitted cost, retained by its sender.
///
/// Only settlement uses this in-memory receipt; the ledger still persists
/// [`Lease`] values while they are active.
#[derive(Clone, Copy)]
pub(crate) struct LeaseReceipt<'a> {
    /// Identifies the lease to settle.
    pub(crate) id: &'a str,
    /// Cost admitted before any local reset removed the lease.
    pub(crate) admitted_cost: u32,
}

use super::{Deferral, DeferralReason};

/// What a response said about the allowance it was charged to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Observed {
    /// Reported point cost when this is a GraphQL operation.
    pub(crate) points: Option<u32>,
    /// Size of the allowance.
    pub(crate) limit: Option<u32>,
    /// Units GitHub says remain.
    pub(crate) remaining: Option<u32>,
    /// When the window resets.
    pub(crate) reset_at: Option<DateTime<Utc>>,
    /// Time before which GitHub asked not to be called again.
    pub(crate) cooldown_until: Option<DateTime<Utc>>,
}

/// What this host believes about one rate-limit bucket.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct Allowance {
    /// Most recent cost of the sole watch rollup operation in this bucket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) estimated_points: Option<u32>,
    /// Size of the allowance, once observed.
    #[serde(default)]
    pub(crate) limit: Option<u32>,
    /// Lowest remaining count seen in the current window, less the cost of
    /// requests whose outcome is unknown. `None` until a response says.
    #[serde(default)]
    pub(crate) remaining: Option<u32>,
    /// When the current window resets.
    #[serde(default)]
    pub(crate) reset_at: Option<DateTime<Utc>>,
    /// Time before which GitHub asked not to be called.
    #[serde(default)]
    pub(crate) cooldown_until: Option<DateTime<Utc>>,
    /// Uncertain costs awaiting the first balance in this window.
    #[serde(default)]
    pub(super) pending_cost: u32,
    /// Recent estimates already debited at expiry, for late reports.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) expired: BTreeMap<String, u32>,
    /// Requests in flight.
    #[serde(default)]
    pub(crate) leases: Vec<Lease>,
}

/// Every allowance this host knows of, keyed by bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ledger {
    /// Format version; a file with another version is not interpreted.
    pub(crate) version: u32,
    /// Allowances by bucket key.
    #[serde(default)]
    pub(crate) allowances: BTreeMap<String, Allowance>,
    /// Installations whose account is known to lack the Event Streams
    /// preview, by installation key, with the time the finding lapses.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) streams_disabled_until: BTreeMap<String, DateTime<Utc>>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            version: LEDGER_VERSION,
            allowances: BTreeMap::new(),
            streams_disabled_until: BTreeMap::new(),
        }
    }
}

impl Ledger {
    /// Drop allowances that hold no information about the present.
    pub(crate) fn prune(&mut self, now: DateTime<Utc>) {
        // Keep a bounded cache of hints in stable key order. Active leases,
        // balances and cooldowns never compete with hints for these slots.
        let mut idle_slots = 64_usize;
        self.allowances.retain(|_, allowance| {
            allowance.refresh(now);
            if allowance.has_active_state() {
                return true;
            }
            let keep = allowance.estimated_points.is_some() && idle_slots > 0;
            idle_slots -= usize::from(keep);
            keep
        });
        self.streams_disabled_until.retain(|_, until| *until > now);
    }
}

impl Allowance {
    /// Whether eviction would lose quota information needed for admission.
    fn has_active_state(&self) -> bool {
        self.pending_cost != 0
            || self.remaining.is_some()
            || self.cooldown_until.is_some()
            || !self.leases.is_empty()
    }

    /// Units reserved by requests in flight.
    fn reserved(&self) -> u32 {
        self.leases
            .iter()
            .fold(0, |total, lease| total.saturating_add(lease.cost))
    }

    /// Charge `cost` to the window, when its size is known.
    fn charge(&mut self, cost: u32) {
        if let Some(left) = self.remaining.as_mut() {
            *left = left.saturating_sub(cost);
        } else {
            self.pending_cost = self.pending_cost.saturating_add(cost);
        }
    }

    /// Bring the allowance up to `now`: end a window that has reset, lift an
    /// expired cooldown, and retire abandoned reservations.
    ///
    /// A reservation that expires was made by a process that never reported
    /// back. Its request may have been sent, so its cost stays charged for
    /// the rest of the window.
    fn refresh(&mut self, now: DateTime<Utc>) {
        if self.reset_at.is_some_and(|reset_at| reset_at <= now) {
            // A reset replaces the balance, but requests may still be in
            // flight. Keep them against the concurrency and reserve limits.
            self.leases
                .retain(|lease| Some(lease.expires_at) > self.reset_at);
            self.expired.clear();
            self.pending_cost = 0;
            self.reset_at = None;
            self.remaining = None;
        }
        if self.cooldown_until.is_some_and(|until| until <= now) {
            self.cooldown_until = None;
        }
        let (live, abandoned): (Vec<Lease>, Vec<Lease>) = std::mem::take(&mut self.leases)
            .into_iter()
            .partition(|lease| lease.expires_at > now);
        self.leases = live;
        for lease in abandoned {
            self.charge(lease.cost);
            // Eviction can only overcharge a very late report, never refund it.
            if self.expired.len() >= 64 {
                self.expired.pop_first();
            }
            self.expired.insert(lease.id, lease.cost);
        }
    }

    /// When the earliest reservation in flight is presumed abandoned.
    fn next_expiry(&self) -> Option<DateTime<Utc>> {
        self.leases.iter().map(|lease| lease.expires_at).min()
    }

    /// Why `cost` more units cannot be spent now, if they cannot.
    fn refusal(&self, cost: u32, policy: Policy) -> Option<Deferral> {
        if self.cooldown_until.is_some() {
            return Some(Deferral {
                reason: DeferralReason::Cooldown,
                until: self.cooldown_until,
            });
        }
        let busy = Deferral {
            reason: DeferralReason::Busy,
            until: self.next_expiry(),
        };
        if self.leases.len() >= policy.max_in_flight {
            return Some(busy);
        }
        let Some(remaining) = self.remaining else {
            // Nothing is known about this window. One request may find
            // out; the rest wait for what it learns, so a reset does not
            // release every waiting process at once.
            return (!self.leases.is_empty()).then_some(busy);
        };
        let available = remaining.saturating_sub(self.reserved());
        let needed = policy.reserve.saturating_add(cost);
        (available < needed).then_some(Deferral {
            reason: DeferralReason::Reserve,
            until: self.reset_at,
        })
    }

    /// Reserve the cost of `lease`, or say why it cannot be reserved.
    ///
    /// # Errors
    ///
    /// Returns the [`Deferral`] reason when the request must not be sent now.
    pub(crate) fn admit(
        &mut self,
        lease: Lease,
        now: DateTime<Utc>,
        policy: Policy,
    ) -> Result<(), Deferral> {
        self.refresh(now);
        if let Some(refused) = self.refusal(lease.cost, policy) {
            return Err(refused);
        }
        self.expired.remove(&lease.id);
        self.leases.push(lease);
        Ok(())
    }

    /// Record how the request named by `receipt` ended.
    ///
    /// `observed` is `None` when no response arrived; the request may still
    /// have been counted by GitHub, so its cost stays charged.
    pub(crate) fn settle(
        &mut self,
        receipt: LeaseReceipt<'_>,
        observed: Option<&Observed>,
        now: DateTime<Utc>,
    ) {
        self.refresh(now);
        let points = observed.and_then(|seen| seen.points);
        // An estimate paid by the old window cannot offset a response whose
        // newer window has not yet reported a balance.
        let paid_in_old_window = matches!(
            (self.reset_at, observed.and_then(|seen| seen.reset_at)),
            (Some(known), Some(reported)) if reported > known
        );
        let cost = if let Some(index) = self.leases.iter().position(|lease| lease.id == receipt.id)
        {
            let reserved = self.leases.remove(index).cost;
            points.unwrap_or(reserved)
        } else {
            let paid = self.expired.remove(receipt.id).unwrap_or_default();
            let paid = if paid_in_old_window { 0 } else { paid };
            points.unwrap_or(receipt.admitted_cost).saturating_sub(paid)
        };
        let Some(observed) = observed else {
            self.charge(cost);
            return;
        };
        self.estimated_points = observed.points.or(self.estimated_points);
        self.record(cost, observed);
    }

    /// Fold what a response reported into the allowance.
    fn record(&mut self, cost: u32, observed: &Observed) {
        let is_new_window = match (self.reset_at, observed.reset_at) {
            (Some(known), Some(reported)) => reported > known,
            (None, Some(_)) => true,
            (_, None) => false,
        };
        if is_new_window {
            // A server-reported reset can precede our local clock. Other
            // live requests still reserve capacity until they settle.
            if self.reset_at.is_some() {
                self.expired.clear();
                self.pending_cost = 0;
            }
            self.reset_at = observed.reset_at;
            self.remaining = None;
        }
        // An unplaced count cannot cover this request. Keep its cost pending
        // until a usable balance arrives, even if just one header was absent.
        let reported = self.reset_at.and(observed.remaining);
        if self.remaining.is_some() || reported.is_none() {
            self.charge(cost);
        }
        self.remaining = match (self.remaining, reported) {
            (Some(known), Some(reported)) => Some(known.min(reported)),
            (known, reported) => known.or(reported),
        };
        if let Some(left) = self.remaining.as_mut() {
            *left = left.saturating_sub(std::mem::take(&mut self.pending_cost));
        }
        self.limit = observed.limit.or(self.limit);
        self.cooldown_until = self.cooldown_until.max(observed.cooldown_until);
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "reconciliation_properties.rs"]
mod reconciliation_properties;
