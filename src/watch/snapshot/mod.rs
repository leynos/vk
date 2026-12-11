//! Snapshots: complete, revision-bound reads of a pull request's checks.

mod classify;
mod fetch;
#[cfg(test)]
pub(crate) mod fixtures;
mod model;
mod wire;

pub(crate) use fetch::{GraphqlSnapshots, SnapshotSource};
// Only tests name the kind outside this module; production code reaches it
// through a record.
#[cfg(test)]
pub(crate) use model::CheckKind;
pub(crate) use model::{
    Base, CheckRecord, CheckState, Completeness, Counts, IncompleteReason, PrState, Snapshot,
};
