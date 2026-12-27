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

/// Why a request was not admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Spending more would eat into the reserve until the window resets.
    Reserve,
    /// GitHub asked for a pause.
    Cooldown,
    /// Too many requests are in flight, or the allowance is being probed.
    Busy,
}

/// A refusal and when asking again could succeed, if that is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused {
    /// Why the request was not admitted.
    pub(crate) reason: Refusal,
    /// Earliest time at which the answer could differ.
    pub(crate) until: Option<DateTime<Utc>>,
}

/// What a response said about the allowance it was charged to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Observed {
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
        self.allowances.retain(|_, allowance| {
            allowance.refresh(now);
            !allowance.is_blank()
        });
        self.streams_disabled_until.retain(|_, until| *until > now);
    }
}

impl Allowance {
    /// Whether nothing is known and nothing is in flight.
    const fn is_blank(&self) -> bool {
        self.remaining.is_none() && self.cooldown_until.is_none() && self.leases.is_empty()
    }

    /// Units reserved by requests in flight.
    fn reserved(&self) -> u32 {
        self.leases
            .iter()
            .fold(0, |total, lease| total.saturating_add(lease.cost))
    }

    /// Charge `cost` to the window, when its size is known.
    fn charge(&mut self, cost: u32) {
        self.remaining = self.remaining.map(|left| left.saturating_sub(cost));
    }

    /// Bring the allowance up to `now`: end a window that has reset, lift an
    /// expired cooldown, and retire abandoned reservations.
    ///
    /// A reservation that expires was made by a process that never reported
    /// back. Its request may have been sent, so its cost stays charged for
    /// the rest of the window.
    fn refresh(&mut self, now: DateTime<Utc>) {
        if self.reset_at.is_some_and(|reset_at| reset_at <= now) {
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
        }
    }

    /// When the earliest reservation in flight is presumed abandoned.
    fn next_expiry(&self) -> Option<DateTime<Utc>> {
        self.leases.iter().map(|lease| lease.expires_at).min()
    }

    /// Why `cost` more units cannot be spent now, if they cannot.
    fn refusal(&self, cost: u32, policy: Policy) -> Option<Refused> {
        if self.cooldown_until.is_some() {
            return Some(Refused {
                reason: Refusal::Cooldown,
                until: self.cooldown_until,
            });
        }
        let busy = Refused {
            reason: Refusal::Busy,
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
        (available < needed).then_some(Refused {
            reason: Refusal::Reserve,
            until: self.reset_at,
        })
    }

    /// Reserve the cost of `lease`, or say why it cannot be reserved.
    ///
    /// # Errors
    ///
    /// Returns the [`Refused`] reason when the request must not be sent now.
    pub(crate) fn admit(
        &mut self,
        lease: Lease,
        now: DateTime<Utc>,
        policy: Policy,
    ) -> Result<(), Refused> {
        self.refresh(now);
        if let Some(refused) = self.refusal(lease.cost, policy) {
            return Err(refused);
        }
        self.leases.push(lease);
        Ok(())
    }

    /// Record how the request reserved as `lease_id` ended.
    ///
    /// `observed` is `None` when no response arrived; the request may still
    /// have been counted by GitHub, so its cost stays charged.
    pub(crate) fn settle(
        &mut self,
        lease_id: &str,
        observed: Option<&Observed>,
        now: DateTime<Utc>,
    ) {
        self.refresh(now);
        // A reservation that already expired was charged when it expired.
        let position = self.leases.iter().position(|lease| lease.id == lease_id);
        let cost = position.map_or(0, |index| self.leases.remove(index).cost);
        let Some(measurement) = observed else {
            self.charge(cost);
            return;
        };
        self.record(cost, measurement);
    }

    /// Fold what a response reported into the allowance.
    fn record(&mut self, cost: u32, observed: &Observed) {
        let is_new_window = match (self.reset_at, observed.reset_at) {
            (Some(known), Some(reported)) => reported > known,
            (None, Some(_)) => true,
            (_, None) => false,
        };
        if is_new_window {
            self.reset_at = observed.reset_at;
            self.remaining = observed.remaining;
        } else {
            self.charge(cost);
            // Responses can report a larger count than an earlier one, for
            // instance from another region; only a lower count is believed.
            // A count without a window to place it in would never expire,
            // so it is not kept.
            let reported = self.reset_at.and(observed.remaining);
            self.remaining = match (self.remaining, reported) {
                (Some(known), Some(latest)) => Some(known.min(latest)),
                (known, incoming) => known.or(incoming),
            };
        }
        self.limit = observed.limit.or(self.limit);
        self.cooldown_until = self.cooldown_until.max(observed.cooldown_until);
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
