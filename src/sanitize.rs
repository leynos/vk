//! Neutralize untrusted display text without changing stored GitHub values.
//!
//! Use `single_line` for fields, `markdown_body` for raw Markdown and
//! `multiline` for formatted diffs or decoded HTML. All replace control and
//! bidirectional formatting characters. The multiline paths retain tabs and
//! line feeds. Only raw Markdown normalizes CRLF pairs. Watch diagnostics
//! use `for_display` to bound a sanitized field and mark truncation.
//!
//! The printer, commands, summaries, API diagnostics and watch share this
//! policy. Filter before rendering Markdown and never truncate a body using
//! the bounded watch adapter.

/// Longest sanitized value shown to a reader, in characters.
const MAX_DISPLAY_CHARS: usize = 200;

/// Replace controls in a single field, for example a file name or login.
pub(crate) fn single_line(text: &str) -> String {
    text.chars().map(visible).collect()
}

/// Normalize CRLF in raw Markdown before filtering, for example `"a\r\nb"`.
/// Formatted diffs already have synthesized line feeds and must skip this step.
pub(crate) fn markdown_body(text: &str) -> String {
    if text.contains("\r\n") {
        multiline(&text.replace("\r\n", "\n"))
    } else {
        multiline(text)
    }
}

/// Preserve Markdown layout, including tabs and line feeds in code blocks.
pub(crate) fn multiline(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\n' | '\t' => ch,
            _ => visible(ch),
        })
        .collect()
}

/// Replace controls, including direction overrides, before adding terminal styling.
fn visible(character: char) -> char {
    if character.is_control() || is_bidirectional_control(character) {
        char::REPLACEMENT_CHARACTER
    } else {
        character
    }
}

/// Bound a short watch diagnostic, for example a rejected argument.
pub(crate) fn for_display(text: &str) -> String {
    let mut characters = text.chars();
    let mut shown: String = characters
        .by_ref()
        .take(MAX_DISPLAY_CHARS)
        .map(visible)
        .collect();
    if characters.next().is_some() {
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

    use super::{MAX_DISPLAY_CHARS, for_display, markdown_body, multiline, single_line};

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn cleaned_text_is_stable_and_keeps_only_allowed_layout(input in any::<String>()) {
            let field = single_line(&input);
            let formatted = multiline(&input);
            let bounded = for_display(&input);
            let expected = field.chars().take(MAX_DISPLAY_CHARS).collect::<String>();
            if input.chars().count() > MAX_DISPLAY_CHARS {
                prop_assert_eq!(bounded, format!("{}…", expected));
            } else {
                prop_assert_eq!(bounded, expected);
            }
            prop_assert_eq!(formatted.chars().count(), input.chars().count());
            for (raw, shown) in input.chars().zip(formatted.chars()) {
                let replace = (raw.is_control() && !matches!(raw, '\t' | '\n'))
                    || super::is_bidirectional_control(raw);
                prop_assert_eq!(shown, if replace { '�' } else { raw });
            }
            let body = markdown_body(&input);
            prop_assert_eq!(single_line(&field), field.as_str());
            prop_assert_eq!(markdown_body(&body), body.as_str());
            prop_assert!(!field.chars().any(char::is_control));
            prop_assert!(!body.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n')));
            prop_assert!(!field.chars().chain(body.chars()).any(super::is_bidirectional_control));
            let layout = |text: &str| text.chars().filter(|c| matches!(c, '\t' | '\n')).collect::<String>();
            prop_assert_eq!(layout(&input), layout(&body));
            prop_assert_eq!(field.chars().count(), input.chars().count());
            prop_assert_eq!(body.chars().count(), input.chars().count() - input.matches("\r\n").count());
        }
    }

    #[test]
    fn multiline_preserves_layout_and_long_unicode_bodies() {
        assert_eq!(
            markdown_body("x\r\n\r\ny\rz\r\r\n"),
            "x\n\ny�z�\n",
            "only paired CRLF may insert a line break"
        );
        let body = "**東京** 😀\n\tcode".repeat(50);
        assert_eq!(multiline(&body), body, "preserve Markdown and Unicode");
        assert_eq!(
            single_line("a\nb\tc"),
            "a�b�c",
            "fields cannot insert layout"
        );
    }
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
