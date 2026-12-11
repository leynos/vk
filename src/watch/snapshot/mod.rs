//! Snapshots: complete, revision-bound reads of a pull request's checks or
//! of one workflow run.

mod classify;
mod diff;
mod fetch;
#[cfg(test)]
pub(crate) mod fixtures;
mod model;
mod response;
mod run;
mod tokens;
mod wire;

/// Most check or job records collected for one snapshot.
const MAX_RECORDS: usize = 1000;

pub(crate) use diff::{CheckChange, check_changes};
pub(crate) use fetch::{GraphqlSnapshots, SnapshotSource};
pub(crate) use run::RunSnapshots;
pub(crate) use tokens::Tokens;
// Only tests name the kind outside this module; production code reaches it
// through a record or a change.
#[cfg(test)]
pub(crate) use model::CheckKind;
pub(crate) use model::{
    Base, CheckRecord, CheckState, Completeness, Counts, IncompleteReason, PrState, Snapshot,
};
