//! Rust type aliases for GitHub's GraphQL custom scalars.
//!
//! `graphql_client` codegen resolves each custom scalar named in a `.graphql`
//! document to a Rust type of the same name that must be in scope of the
//! `#[derive(GraphQLQuery)]`. GitHub's schema declares several scalars (for
//! example `DateTime`, `URI`, and `BigInt`) that have no built-in mapping, so a
//! single shared module supplies the aliases and every operation module that
//! needs them writes `use crate::api::scalars::*;`.
//!
//! Keep this module the sole home for scalar aliases: adding a new operation
//! that references an as-yet-unmapped scalar surfaces as a compile error naming
//! the missing type, and the fix is to add the alias here rather than in the
//! consumer.

// `DateTime` is consumed by reviews (`submittedAt`), `URI` by review threads
// and watch, `BigInt` by resolve (`fullDatabaseId`), and `GitObjectID` by watch.

/// GitHub's `DateTime` scalar: an ISO-8601 instant in UTC.
pub(crate) type DateTime = chrono::DateTime<chrono::Utc>;

/// GitHub's `URI` scalar: an absolute URI transported as a string.
#[expect(
    clippy::upper_case_acronyms,
    reason = "the alias must match the schema scalar name exactly for codegen"
)]
pub(crate) type URI = String;

/// GitHub's `GitObjectID` scalar: a Git object identifier transported as text.
pub(crate) type GitObjectID = String;

/// GitHub's `BigInt` scalar: a non-fractional signed whole number that may
/// exceed 32 bits, encoded as a string on the wire.
pub(crate) type BigInt = String;

/// Check the signed GraphQL Int range before widening for generated variables.
/// For example, 42 becomes `Some(42)`, while `2_147_483_648` yields `None`.
pub(crate) fn graphql_number(number: u64) -> Option<i64> {
    i32::try_from(number).ok().map(i64::from)
}
