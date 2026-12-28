//! Serde predicates for boolean CLI flags.

/// Returns `true` when the provided flag is `false`.
///
/// Serde uses this helper in `skip_serializing_if` attributes, so the predicate must accept `&bool`.
///
/// # Examples
///
/// ```rust,ignore
/// use crate::bool_predicates;
///
/// assert!(bool_predicates::not(&false));
/// assert!(!bool_predicates::not(&true));
/// ```
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "matches other module variant and keeps lint output clean"
)]
#[must_use]
pub(crate) const fn not(value: &bool) -> bool {
    !*value
}
