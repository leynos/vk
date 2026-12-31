//! Check that details collapse preserves summary order and literal Markdown.

use super::collapse_details;
use proptest::prelude::*;

proptest! {
    #[test]
    fn collapse_preserves_inline_summary_text_order(
        prefix in "[a-z]{1,20}",
        before_nested in "[a-z]{1,20}",
        nested in "[a-z]{1,20}",
        after_nested in "[a-z]{1,20}",
        suffix in "[a-z]{1,20}",
    ) {
        let input = format!(
            concat!(
                "<details><summary>{}<span>{}",
                "<em>{}</em>{}</span>{}",
                "</summary>hidden</details>"
            ),
            prefix,
            before_nested,
            nested,
            after_nested,
            suffix,
        );
        let expected = format!("\u{25B6} {prefix}{before_nested}{nested}{after_nested}{suffix}\n");

        prop_assert_eq!(collapse_details(&input), expected);
    }

    #[test]
    fn markdown_literals_survive_html_parsing(label in "[a-z]{1,20}", nested in any::<bool>()) {
        let literal = format!("`Vec<{label}>` [{label}](<https://example.org/{label}>)");
        let input = if nested {
            format!("<div>\n\n{literal}\n\n</div>")
        } else {
            literal.clone()
        };
        let output = collapse_details(&input);
        prop_assert!(output.contains(&literal), "lost {:?} from {:?}", literal, output);
    }
}
