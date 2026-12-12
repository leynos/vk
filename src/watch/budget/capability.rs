//! Remember that an installation's account lacks the Event Streams preview.
//!
//! Most accounts are not enrolled, and every watch would otherwise spend a
//! request to be told so again. The finding is kept beside the allowances in
//! the ledger file, for one hour, and only for the exact refusal that means
//! "not enrolled": any other refusal is asked about again next time.

use chrono::Duration as ChronoDuration;

use super::file::FileBudget;
use crate::watch::clock::Clock;

/// Minutes for which a "not enrolled" finding is believed.
const DISABLED_FOR_MINUTES: i64 = 60;

/// What this host knows about event streams for an installation.
pub(crate) trait StreamCapability {
    /// Whether the installation was recently found not to be enrolled.
    fn is_known_disabled(&self, installation_id: u64) -> bool;
    /// Record that the installation is not enrolled.
    fn note_disabled(&self, installation_id: u64);
}

impl<C: Clock> StreamCapability for FileBudget<'_, C> {
    fn is_known_disabled(&self, installation_id: u64) -> bool {
        let key = self.installation_key(installation_id);
        let now = self.now();
        // A ledger that cannot be read knows nothing; asking GitHub again
        // is then deferred by the ledger like any other request.
        self.store()
            .update(|ledger| {
                ledger
                    .streams_disabled_until
                    .get(&key)
                    .is_some_and(|until| *until > now)
            })
            .unwrap_or(false)
    }

    fn note_disabled(&self, installation_id: u64) {
        let key = self.installation_key(installation_id);
        let until = self.now() + ChronoDuration::minutes(DISABLED_FOR_MINUTES);
        let noted = self.store().update(|ledger| {
            ledger.streams_disabled_until.insert(key, until);
        });
        if let Err(error) = noted {
            // Forgetting costs one request next time, nothing more.
            tracing::debug!(%error, "could not record that event streams are not enabled");
        }
    }
}

#[cfg(test)]
#[path = "capability_tests.rs"]
mod tests;
