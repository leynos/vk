//! Neutralize untrusted text before it reaches a terminal or a diagnostic.
//!
//! Check names, branch names, and rejected arguments come from outside the
//! program. A control character in one of them could rewrite the transcript a
//! human is reading, so every control character is replaced before display,
//! and so is every character that reorders the text around it.

/// Longest sanitized value shown to a reader, in characters.
const MAX_DISPLAY_CHARS: usize = 200;

/// Replace control characters in `text` and bound its length.
///
/// # Examples
///
/// ```ignore
/// assert_eq!(for_display("ok\u{1b}[31m"), "ok\u{fffd}[31m");
/// ```
pub(crate) fn for_display(text: &str) -> String {
    let mut shown: String = text
        .chars()
        .take(MAX_DISPLAY_CHARS)
        .map(|character| {
            if character.is_control() || is_bidirectional_control(character) {
                char::REPLACEMENT_CHARACTER
            } else {
                character
            }
        })
        .collect();
    if text.chars().nth(MAX_DISPLAY_CHARS).is_some() {
        shown.push('…');
    }
    shown
}

/// Whether `character` reorders the text around it when displayed, so that
/// what a reader sees is not what was written.
const fn is_bidirectional_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    //! Tests for display sanitization.

    use super::{MAX_DISPLAY_CHARS, for_display};
    use rstest::rstest;

    #[rstest]
    #[case::plain("build / test (linux)", "build / test (linux)")]
    #[case::escape("ok\u{1b}[31m", "ok\u{fffd}[31m")]
    #[case::newline("a\nb\rc", "a\u{fffd}b\u{fffd}c")]
    #[case::unicode("vérifié ✓", "vérifié ✓")]
    #[case::bidirectional_override("a\u{202e}b\u{2066}c\u{200f}", "a\u{fffd}b\u{fffd}c\u{fffd}")]
    fn replaces_control_characters(#[case] input: &str, #[case] expected: &str) {
        assert_eq!(
            for_display(input),
            expected,
            "control characters must be replaced and other text preserved"
        );
    }

    #[test]
    fn truncates_long_values_with_an_ellipsis() {
        let shown = for_display(&"x".repeat(MAX_DISPLAY_CHARS + 5));
        assert_eq!(
            shown.chars().count(),
            MAX_DISPLAY_CHARS + 1,
            "a long value keeps the bound plus one ellipsis"
        );
        assert!(shown.ends_with('…'), "truncation must be visible: {shown}");
    }
}
