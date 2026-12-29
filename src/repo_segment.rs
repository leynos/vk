//! Validation for GitHub owner and repository path segments.
//!
//! App installation lookups interpolate the owner and repository into a URL
//! path. Rejecting path and query delimiters here prevents a crafted
//! `owner/repo?x` from changing the request target instead of naming the
//! intended repository.

/// Return whether `segment` is a safe GitHub owner or repository segment.
///
/// # Examples
///
/// ```
/// # use vk::repo_segment::is_valid_segment;
/// assert!(is_valid_segment("leynos"), "ordinary owners are valid");
/// assert!(is_valid_segment("my.repo"), "dots within names are valid");
/// assert!(!is_valid_segment("repo?x"), "query delimiters are invalid");
/// assert!(!is_valid_segment(".."), "parent directory segments are invalid");
/// ```
#[must_use]
pub(crate) fn is_valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    //! Tests for repository segment validation.

    use rstest::rstest;

    use super::is_valid_segment;

    #[rstest]
    #[case("leynos", true)]
    #[case("repo-name_1.2", true)]
    #[case("", false)]
    #[case(".", false)]
    #[case("..", false)]
    #[case("repo?x", false)]
    #[case("repo#fragment", false)]
    #[case("owner/name", false)]
    #[case("repo%3Fx", false)]
    #[case("repo name", false)]
    fn validates_path_safe_segments(#[case] input: &str, #[case] expected: bool) {
        assert_eq!(
            is_valid_segment(input),
            expected,
            "unexpected validation for {input:?}"
        );
    }
}

#[cfg(test)]
#[path = "repo_segment/property_tests.rs"]
mod property_tests;
