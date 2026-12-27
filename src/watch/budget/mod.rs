//! A request budget shared by every `vk watch` process on this host.
//!
//! GitHub gives an App installation one allowance however many processes
//! use it. Every watch request therefore asks a [`Budget`] for admission
//! first and reports back afterwards. The production budget
//! ([`FileBudget`]) keeps its ledger in a small file under the user's state
//! directory; it has no daemon, listener, or leader. A request that is not
//! admitted is deferred, never sent anyway.

mod capability;
mod file;
mod headers;
mod model;
mod store;

use std::future::Future;
use std::pin::Pin;

use chrono::{DateTime, Utc};

pub(crate) use capability::StreamCapability;
pub(crate) use file::{FileBudget, Reserves};
#[cfg(test)]
pub(crate) use headers::Pause;
pub(crate) use headers::{RateReport, is_rate_limited, rate_report};
pub(crate) use store::{LedgerStore, StoreError};

/// Which of GitHub's allowances a request is charged to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    /// REST requests, counted singly.
    Rest,
    /// GraphQL requests, charged in points.
    Graphql,
}

/// Whose allowance a credential draws on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Account {
    /// The App itself, authenticated with a signed JWT.
    App,
    /// One installation of the App, authenticated with its token.
    Installation(u64),
}

/// The allowance one request is charged to.
///
/// The API host and the App are fixed for a budget, so they are not
/// repeated here. Neither the process, the repository, nor the token value
/// identifies a separate allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Bucket {
    /// Whose allowance.
    pub(crate) account: Account,
    /// Which API family.
    pub(crate) family: Family,
}

/// Why a request was deferred instead of sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeferralReason {
    /// Sending would spend allowance held in reserve.
    Reserve,
    /// GitHub asked for a pause.
    Cooldown,
    /// Other requests against the same allowance are still in flight.
    Busy,
    /// The ledger could not be locked, read, or written.
    LedgerUnavailable,
}

impl Family {
    /// Stable name used as a metric label.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Rest => "rest",
            Self::Graphql => "graphql",
        }
    }
}

impl DeferralReason {
    /// Stable name used in documents.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Reserve => "quota_reserve",
            Self::Cooldown => "rate_limit_cooldown",
            Self::Busy => "quota_busy",
            Self::LedgerUnavailable => "quota_ledger_unavailable",
        }
    }
}

/// A request that was not admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Deferral {
    /// Why.
    pub(crate) reason: DeferralReason,
    /// Earliest time at which asking again could succeed, when known.
    pub(crate) until: Option<DateTime<Utc>>,
}

/// Proof that a request was admitted; it is handed back when the request
/// ends.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Reservation {
    /// Ledger key of the allowance charged.
    key: String,
    /// Identifies the reservation within that allowance.
    lease_id: String,
    /// Exact cost retained when a local reset removes the ledger lease.
    cost: u32,
}

/// A future that borrows its budget.
pub(crate) type Admission<'a> = Pin<Box<dyn Future<Output = Result<Reservation, Deferral>> + 'a>>;

/// A settlement that completes only after the ledger update has finished.
pub(crate) type Settlement<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// Admits requests against a shared allowance.
///
/// Permitted callers: `api::ApiClient` only. Every authenticated request
/// crosses that client, so nothing else needs to reserve.
pub(crate) trait Budget {
    /// Ask to send one request charged to `bucket`.
    ///
    /// Resolves to a [`Deferral`] when the request must not be sent now.
    fn reserve(&self, bucket: Bucket) -> Admission<'_>;

    /// Record how an admitted request ended; `report` is `None` when no
    /// response arrived.
    ///
    /// Settling returns no error: the request has already been sent, and
    /// its caller has nothing to undo. Each implementation decides what an
    /// unrecordable outcome costs; see [`FileBudget`].
    fn settle(&self, reservation: Reservation, report: Option<&RateReport>) -> Settlement<'_>;
}

#[cfg(test)]
pub(crate) mod fake {
    //! Budgets for tests: one that admits everything and records it, and
    //! one that defers everything.

    use std::cell::RefCell;

    use super::{
        Admission, Bucket, Budget, Deferral, DeferralReason, RateReport, Reservation, Settlement,
        StreamCapability,
    };

    /// Admits every request and records what crossed it.
    #[derive(Default)]
    pub(crate) struct OpenBudget {
        /// Buckets reserved, in order.
        pub(crate) reserved: RefCell<Vec<Bucket>>,
        /// Reports settled, in order; `None` for a request without a response.
        pub(crate) settled: RefCell<Vec<Option<RateReport>>>,
    }

    impl Budget for OpenBudget {
        fn reserve(&self, bucket: Bucket) -> Admission<'_> {
            let lease_id = self.reserved.borrow().len().to_string();
            self.reserved.borrow_mut().push(bucket);
            Box::pin(async move {
                Ok(Reservation {
                    key: String::new(),
                    lease_id,
                    cost: 1,
                })
            })
        }

        fn settle(&self, _reservation: Reservation, report: Option<&RateReport>) -> Settlement<'_> {
            let report = report.copied();
            Box::pin(async move { self.settled.borrow_mut().push(report) })
        }
    }

    /// Remembers what it is told about the preview, for one test.
    #[derive(Default)]
    pub(crate) struct FakeCapability {
        /// Installations noted as lacking the preview.
        pub(crate) disabled: RefCell<Vec<u64>>,
    }

    impl StreamCapability for FakeCapability {
        fn is_known_disabled(
            &self,
            installation_id: u64,
        ) -> super::capability::CapabilityResult<'_, bool> {
            Box::pin(async move { Ok(self.disabled.borrow().contains(&installation_id)) })
        }

        fn note_disabled(
            &self,
            installation_id: u64,
        ) -> super::capability::CapabilityResult<'_, ()> {
            Box::pin(async move {
                self.disabled.borrow_mut().push(installation_id);
                Ok(())
            })
        }
    }

    /// Defers every request for one reason.
    pub(crate) struct ClosedBudget(pub(crate) DeferralReason);

    impl Budget for ClosedBudget {
        fn reserve(&self, _bucket: Bucket) -> Admission<'_> {
            let deferral = Deferral {
                reason: self.0,
                until: None,
            };
            Box::pin(async move { Err(deferral) })
        }

        fn settle(
            &self,
            _reservation: Reservation,
            _report: Option<&RateReport>,
        ) -> Settlement<'_> {
            Box::pin(async {})
        }
    }
}
