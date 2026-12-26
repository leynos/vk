//! Remember that an installation's account lacks the Event Streams preview.
//!
//! Most accounts are not enrolled, and every watch would otherwise spend a
//! request to be told so again. The finding is kept beside the allowances in
//! the ledger file, for one hour, and only for the exact refusal that means
//! "not enrolled": any other refusal is asked about again next time.

use chrono::Duration as ChronoDuration;
use std::{future::Future, pin::Pin};

use super::StoreError;
use super::file::FileBudget;
use super::store::run_blocking;
use crate::watch::clock::Clock;

/// Minutes for which a "not enrolled" finding is believed.
const DISABLED_FOR_MINUTES: i64 = 60;

/// Result of one ledger-backed stream capability operation.
pub(crate) type CapabilityResult<'a, T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + 'a>>;

/// What this host knows about event streams for an installation.
///
/// Asking is a query: it neither locks nor writes the ledger. Both methods
/// report a ledger they cannot use, and the caller decides what that means.
pub(crate) trait StreamCapability {
    /// Whether the installation was recently found not to be enrolled.
    ///
    /// # Errors
    ///
    /// Returns the [`StoreError`] when the ledger cannot be read.
    fn is_known_disabled(&self, installation_id: u64) -> CapabilityResult<'_, bool>;
    /// Record that the installation is not enrolled.
    ///
    /// # Errors
    ///
    /// Returns the [`StoreError`] when the ledger cannot be updated.
    fn note_disabled(&self, installation_id: u64) -> CapabilityResult<'_, ()>;
}

impl<C: Clock> StreamCapability for FileBudget<'_, C> {
    fn is_known_disabled(&self, installation_id: u64) -> CapabilityResult<'_, bool> {
        let key = self.installation_key(installation_id);
        let now = self.now();
        let store = self.store().clone();
        Box::pin(async move {
            run_blocking(move || {
                store.peek(|ledger| {
                    ledger
                        .streams_disabled_until
                        .get(&key)
                        .is_some_and(|until| *until > now)
                })
            })
            .await
        })
    }

    fn note_disabled(&self, installation_id: u64) -> CapabilityResult<'_, ()> {
        let key = self.installation_key(installation_id);
        let until = self.now() + ChronoDuration::minutes(DISABLED_FOR_MINUTES);
        let store = self.store().clone();
        Box::pin(async move {
            run_blocking(move || {
                store.update(|ledger| {
                    ledger.streams_disabled_until.insert(key, until);
                })
            })
            .await
        })
    }
}

#[cfg(test)]
#[path = "capability_tests.rs"]
mod tests;
