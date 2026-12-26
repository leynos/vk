//! Serde predicates for boolean CLI flags.

/// Returns `true` when the provided flag is `false`.
///
/// Serde uses this helper in `skip_serializing_if` attributes, so the predicate must accept `&bool`.
///
/// # Examples
///
/// For example, a false CLI flag is omitted during serialization.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "matches other module variant and keeps lint output clean"
)]
#[must_use]
pub(crate) fn not(value: &bool) -> bool {
    !*value
}

#[cfg(test)]
mod tests {
    //! A false default must not overwrite configured CLI values.
    use rstest::rstest;

    #[rstest]
    #[case(false, true)]
    #[case(true, false)]
    fn only_false_is_omitted(#[case] flag: bool, #[case] omitted: bool) {
        assert_eq!(super::not(&flag), omitted, "unexpected omission for {flag}");
    }
}
