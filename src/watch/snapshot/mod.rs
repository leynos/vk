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
// Selection decides on a record's kind, not its name; tests use the name to
// show that a readable check sharing it is not mistaken for an unreadable one.
#[cfg(test)]
pub(crate) use fetch::INACCESSIBLE_CHECK;
pub(crate) use model::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, Counts, Evidence, IncompleteReason,
    PrState, Requirement, Snapshot,
};
pub(crate) use response::answered;
pub(crate) use run::RunSnapshots;
pub(crate) use tokens::Tokens;
