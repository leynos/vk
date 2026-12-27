//! Validated GitHub identifiers shared by command and protocol boundaries.

use std::fmt;

/// An issue or pull-request number within GraphQL's signed `Int` range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ResourceNumber(i32);

impl ResourceNumber {
    /// Validate a GitHub issue or pull-request number for GraphQL transport.
    ///
    /// For example, `parse(1)` succeeds and `parse(u64::MAX)` fails.
    pub(crate) fn parse(value: u64) -> Option<Self> {
        i32::try_from(value).ok().map(Self)
    }

    /// Widen the validated number for generated GraphQL variables.
    ///
    /// For example, resource number 7 becomes GraphQL integer 7.
    pub(crate) fn graphql(self) -> i64 {
        i64::from(self.0)
    }

    /// Preserve the number for URL paths and diagnostics.
    ///
    /// For example, resource number 7 becomes URL path component `7`.
    pub(crate) fn get(self) -> u64 {
        u64::from(self.0.unsigned_abs())
    }
}

impl fmt::Display for ResourceNumber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// A positive database ID for a GitHub comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CommentId(u64);

impl CommentId {
    /// Validate a decimal comment ID at an inbound boundary.
    ///
    /// For example, `parse(7)` succeeds and `parse(0)` fails.
    pub(crate) fn parse(value: u64) -> Option<Self> {
        (value != 0).then_some(Self(value))
    }

    /// Extract the value for an external API or diagnostic.
    ///
    /// For example, comment ID 7 becomes decimal value 7.
    pub(crate) fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for CommentId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// A non-empty GraphQL global ID for a review thread.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ThreadId(String);

impl ThreadId {
    /// Validate a thread ID received from GitHub.
    ///
    /// For example, `parse("PRRT_7")` succeeds and `parse(" ")` fails.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        (!value.trim().is_empty()).then(|| Self(value.to_owned()))
    }

    /// Borrow the ID for a GraphQL mutation variable.
    ///
    /// For example, a thread created from `PRRT_7` yields `PRRT_7`.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ThreadId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[cfg(test)]
pub(crate) fn test_comment_id(value: u64) -> CommentId {
    CommentId::parse(value).expect("fixture comment ID must be positive")
}

#[cfg(test)]
pub(crate) fn test_resource_number(value: u64) -> ResourceNumber {
    ResourceNumber::parse(value).expect("fixture resource number must be representable")
}

#[cfg(test)]
mod tests {
    //! Boundary examples for identifiers carried between use cases.

    use super::{CommentId, ResourceNumber, ThreadId};
    use rstest::rstest;

    #[rstest]
    #[case::zero(0, true)]
    #[case::first(1, true)]
    #[case::largest_graphql_int(i32::MAX as u64, true)]
    #[case::one_too_large(i32::MAX as u64 + 1, false)]
    #[case::largest_u64(u64::MAX, false)]
    fn resource_number_range(#[case] value: u64, #[case] is_valid: bool) {
        assert_eq!(
            ResourceNumber::parse(value).is_some(),
            is_valid,
            "unexpected GraphQL resource-number validity for {value}"
        );
    }

    #[rstest]
    #[case::zero(0, false)]
    #[case::first(1, true)]
    #[case::largest(u64::MAX, true)]
    fn comment_id_must_be_positive(#[case] value: u64, #[case] is_valid: bool) {
        assert_eq!(
            CommentId::parse(value).is_some(),
            is_valid,
            "unexpected comment-ID validity for {value}"
        );
    }

    #[rstest]
    #[case::empty("", false)]
    #[case::spaces("  ", false)]
    #[case::github_id("PRRT_example", true)]
    fn thread_id_must_be_nonempty(#[case] value: &str, #[case] is_valid: bool) {
        assert_eq!(
            ThreadId::parse(value).is_some(),
            is_valid,
            "unexpected thread-ID validity for {value:?}"
        );
    }
}
