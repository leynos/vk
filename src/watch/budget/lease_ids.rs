//! Allocate reservation sequences shared by budgets in one process.
//!
//! `FileBudget` receives a cloned source so independent instances cannot reuse a
//! live identifier. Tests supply a fresh source instead of resetting global state.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// Shared sequence within the process identifier namespace used by `FileBudget`.
#[derive(Clone, Default)]
pub(super) struct LeaseIds(Arc<AtomicU64>);

impl LeaseIds {
    /// Share the production sequence across every budget in this process.
    pub(super) fn process() -> Self {
        static IDS: OnceLock<LeaseIds> = OnceLock::new();
        IDS.get_or_init(Self::default).clone()
    }

    /// Allocate the next sequence from this source, starting at zero.
    pub(super) fn next(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed)
    }
}
