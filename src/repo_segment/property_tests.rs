//! Check the path-segment rule over arbitrary Unicode and ASCII text.

use proptest::prelude::*;

use super::is_valid_segment;

proptest! {
    #[test]
    fn only_safe_non_dot_segments_are_accepted(segment in any::<String>()) {
        let expected = !segment.is_empty()
            && !matches!(segment.as_str(), "." | "..")
            && segment.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
            });
        prop_assert_eq!(
            is_valid_segment(&segment), expected,
            "path-segment validity differs for {:?}", segment
        );
    }
}
