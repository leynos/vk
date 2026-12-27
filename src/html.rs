//! HTML utilities for comment rendering.

use html5ever::driver::ParseOpts;
use html5ever::parse_document;
use html5ever::tendril::TendrilSink as _;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::borrow::Cow;
use std::default::Default;
/// Carriage-return character normalized from input text.
const CARRIAGE_RETURN: char = '\r';
/// Line-feed character used as the normalized line ending.
const LINE_FEED: char = '\n';

/// Normalize carriage returns to line feeds while preserving other text.
fn normalize_line_endings(input: &str) -> Cow<'_, str> {
    if !input.contains(CARRIAGE_RETURN) {
        return Cow::Borrowed(input);
    }

    let mut owned = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == CARRIAGE_RETURN {
            if matches!(chars.peek(), Some(&LINE_FEED)) {
                continue;
            }
            owned.push(LINE_FEED);
        } else {
            owned.push(ch);
        }
    }
    Cow::Owned(owned)
}

/// The document parser indexes only the first definition for each label.
/// Parse disjoint candidate regions to retain duplicates and multiline syntax.
/// Blank or bracket-led lines bound regions, preventing repeated suffix scans.
fn definition_lines(
    input: &str,
    html_blocks: &[std::ops::Range<usize>],
) -> impl Iterator<Item = std::ops::Range<usize>> {
    let mut lines = input.split_inclusive(LINE_FEED).peekable();
    let mut offset = 0;
    std::iter::from_fn(move || {
        let start = lines.by_ref().find_map(|line| {
            let start = offset;
            offset += line.len();
            is_definition_candidate(line)
                .then_some(start)
                .filter(|start| !html_blocks.iter().any(|block| block.contains(start)))
        })?;
        while let Some(next) = lines.next_if(|next| {
            !next.trim_matches([' ', '\t', '\n', '\r']).is_empty() && !is_definition_candidate(next)
        }) {
            offset += next.len();
        }
        input.get(start..offset).map(|source| (start, source))
    })
    .filter_map(definition_span)
}

/// Return a parser-verified span for one independently bounded candidate.
fn definition_span((start, source): (usize, &str)) -> Option<std::ops::Range<usize>> {
    let parser = pulldown_cmark::Parser::new(source);
    let (_, definition) = parser.reference_definitions().iter().next()?;
    Some(start + definition.span.start..start + definition.span.end)
}

/// A definition can start after blockquote markers, but not after code indent.
fn is_definition_candidate(line: &str) -> bool {
    let mut content = line;
    loop {
        let trimmed = content.trim_start_matches(' ');
        if content.len() - trimmed.len() > 3 {
            return false;
        }
        content = trimmed;
        if let Some(quoted) = content.strip_prefix('>') {
            content = quoted;
        } else {
            return content.starts_with('[');
        }
    }
}

/// Split Markdown at code and link boundaries without rewriting the source syntax.
///
/// HTML decoding and whitespace normalization both need these boundaries.
/// For example, the code in `    Vec<T>` must survive both stages verbatim.
pub(crate) fn literal_ranges(input: &str) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
    let mut label_end = 0;
    let parser = Parser::new(input);
    let html_blocks: Vec<_> = Parser::new(input)
        .into_offset_iter()
        .filter_map(|(event, range)| matches!(event, Event::Start(Tag::HtmlBlock)).then_some(range))
        .collect();
    // Definitions are separate from the event stream and may precede or
    // follow their references. Both consumers walk the source forwards.
    let mut ranges: Vec<_> = parser
        .reference_definitions()
        .iter()
        .map(|(_, definition)| definition.span.clone())
        .collect();
    if !ranges.is_empty() {
        ranges.extend(definition_lines(input, &html_blocks));
    }
    ranges.extend(parser.into_offset_iter().filter_map(move |(event, range)| {
        // Opening events span the entire link. Only completed children
        // tell us how far the label extends, including nested images.
        let start = label_end.max(range.start);
        if !matches!(event, Event::Start(_)) {
            label_end = range.end;
        }
        // Emit the destination after the label so code spans and images
        // nested in the label are visited in source order.
        if matches!(event, Event::End(TagEnd::Link | TagEnd::Image)) {
            let source = input.get(start..range.end)?;
            let (_, suffix) = source.split_once("](")?;
            let destination = suffix.trim_start();
            return destination
                .starts_with('<')
                .then_some(range.end - destination.len()..range.end);
        }
        matches!(
            event,
            Event::Code(_)
                | Event::Start(
                    Tag::CodeBlock(_)
                        | Tag::Link {
                            link_type: LinkType::Autolink | LinkType::Email,
                            ..
                        }
                )
        )
        .then_some(range)
    }));
    // Prefer a complete multiline definition over its first line.
    ranges.sort_unstable_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
    ranges.dedup();
    ranges.into_iter()
}

/// Escape code and link destinations before HTML parsing, retaining its Markdown delimiters.
fn protect_literals(input: &str) -> String {
    // An explicit body also preserves indentation before the first code block.
    let mut output = String::from("<body>");
    let mut cursor = 0;
    for range in literal_ranges(input) {
        if range.start < cursor {
            continue;
        }
        output.push_str(input.get(cursor..range.start).unwrap_or_default());
        let code = input.get(range.clone()).unwrap_or_default();
        output.push_str(&code.replace('&', "&amp;").replace('<', "&lt;"));
        cursor = range.end;
    }
    output.push_str(input.get(cursor..).unwrap_or_default());
    output
}

/// Collapse root `<details>` blocks in the given text.
///
/// Each root-level `<details>` tag is replaced by the contents of its direct
/// `<summary>` child prefixed with a triangle marker. Nested `<details>` blocks
/// are discarded.
///
/// # Examples
///
/// ```
/// use vk::html::collapse_details;
/// let input = "<details><summary>hi</summary><p>hidden</p></details>";
/// assert_eq!(collapse_details(input), "\u{25B6} hi\n");
/// ```
#[must_use]
pub fn collapse_details(input: &str) -> String {
    let normalised = normalize_line_endings(input);
    let protected = protect_literals(&normalised);
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(protected);
    let mut out = String::new();
    for child in dom.document.children.borrow().iter() {
        collapse_node(child, &mut out, false);
    }
    out
}

/// Walk a node tree, preserving visible text and replacing root details.
fn collapse_node(node: &Handle, out: &mut String, in_details: bool) {
    match &node.data {
        NodeData::Element { name, .. }
            if name.local.eq_str_ignore_ascii_case("details")
                && should_collapse_details(node, in_details) =>
        {
            write_collapsed_summary(node, out);
            // drop children entirely when collapsing
        }
        NodeData::Element { name, .. } if name.local.eq_str_ignore_ascii_case("details") => {}
        NodeData::Element { .. } => {
            for child in node.children.borrow().iter() {
                collapse_node(child, out, in_details);
            }
        }
        NodeData::Text { contents } if !in_details => {
            out.push_str(&contents.borrow());
        }
        _ => {}
    }
}

/// Return whether this details node is a collapsible root with a summary.
fn should_collapse_details(node: &Handle, in_details: bool) -> bool {
    !in_details && find_summary_text(node).is_some()
}

/// Append a compact marker and the direct summary text for a details node.
fn write_collapsed_summary(node: &Handle, out: &mut String) {
    if let Some(summary) = find_summary_text(node) {
        out.push('\u{25B6}');
        out.push(' ');
        out.push_str(&summary);
        out.push('\n');
    }
}

/// Find and collect the text from a node's direct summary child.
fn find_summary_text(node: &Handle) -> Option<String> {
    node.children
        .borrow()
        .iter()
        .find_map(|child| match &child.data {
            NodeData::Element { name, .. } if name.local.eq_str_ignore_ascii_case("summary") => {
                Some(collect_text(child))
            }
            _ => None,
        })
}

/// Collect descendant text in document order without rendering markup.
fn collect_text(node: &Handle) -> String {
    let mut text = String::new();
    for child in node.children.borrow().iter() {
        match &child.data {
            NodeData::Text { contents } => text.push_str(&contents.borrow()),
            _ => text.push_str(&collect_text(child)),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    //! Property tests for the HTML rendering helpers.

    use super::*;
    use proptest::prelude::*;
    use std::borrow::Cow;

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
    }

    #[rstest::rstest]
    #[case(r#"[label](<https://example.com> "example](title")"#)]
    #[case("[label](<https://example.com/](path>)")]
    #[case("See [the guide][guide].\n\n[guide]: <https://example.com/docs>")]
    #[case("[guide]: <https://example.com/docs>\n\nSee [guide] and `X<T>`.")]
    #[case(
        "[guide]: <https://example.com/first>\n[guide]: <https://example.com/second>\n\nSee [guide]."
    )]
    #[case(
        "[guide]: <https://example.com/first>\n[guide]:\n  <https://example.com/second>\n\nSee [guide]."
    )]
    #[case(
        "[guide]: <https://example.com/first>\n[guide]: <https://example.com/second>\n  \"a multiline\n  text <title>\"\n\nSee [guide]."
    )]
    #[case(
        "[guide]: <https://example.com/first>\n[guide\n]: <https://example.com/second>\n\nSee [guide]."
    )]
    #[case(
        "> [guide]: <https://example.com/first>\n> [guide]:\n> <https://example.com/second>\n\nSee [guide]."
    )]
    #[case("[label](<https://example.com>)")]
    #[case("[`code`](<https://example.com?a=b&c=d>)")]
    #[case("![alt](<https://example.com/logo>)")]
    fn preserve_link_destinations(#[case] input: &str) {
        assert_eq!(
            collapse_details(input),
            input,
            "link destination must survive HTML preprocessing"
        );
    }

    #[test]
    fn bracketed_lines_inside_html_are_not_link_definitions() {
        let input = "<div>\n[guide]: <hidden-tag>\n</div>";
        let output = collapse_details(input);
        assert!(
            !output.contains("<hidden-tag>"),
            "HTML tag inside raw block must not become protected Markdown: {output:?}"
        );
    }

    #[test]
    fn code_with_definition_syntax_remains_literal() {
        let input = "```markdown\n[guide]: <literal-tag>\n```";
        assert_eq!(
            collapse_details(input),
            input,
            "code fences must preserve apparent definitions as literal text"
        );
    }

    #[test]
    fn many_adjacent_duplicate_definitions_remain_visible() {
        use std::fmt::Write as _;
        let mut input = String::new();
        for index in 0..512 {
            writeln!(&mut input, "[guide]: <https://example.com/{index}>")
                .expect("writing to a String cannot fail");
        }
        assert_eq!(
            collapse_details(&input),
            input,
            "each duplicate destination must survive a long definition run"
        );
    }

    #[test]
    fn collapse_replaces_root_details() {
        let input = concat!(
            "before\n",
            "<details><summary>sum</summary>hidden</details>\n",
            "after"
        );
        assert_eq!(collapse_details(input), "before\n\u{25B6} sum\n\nafter");
    }

    #[test]
    fn nested_details_are_hidden() {
        let input = "<details><summary>top</summary><details><summary>inner</summary>foo</details></details>";
        assert_eq!(collapse_details(input), "\u{25B6} top\n");
    }

    #[test]
    fn details_without_summary_removed() {
        let input = "<details><p>foo</p></details>";
        assert_eq!(collapse_details(input), "");
    }

    #[test]
    fn empty_details_block() {
        assert_eq!(collapse_details("<details></details>"), "");
    }

    #[test]
    fn malformed_html_is_handled() {
        let out = collapse_details("<details><summary>bad");
        assert!(out.contains("\u{25B6} bad"));
    }

    #[test]
    fn multiple_root_details() {
        let input = concat!(
            "<details><summary>one</summary>a</details>",
            "<details><summary>two</summary>b</details>"
        );
        assert_eq!(collapse_details(input), "\u{25B6} one\n\u{25B6} two\n");
    }

    #[test]
    fn normalize_line_endings_replaces_bare_carriage_returns() {
        let input = "line1\rline2\r\nline3";
        let normalised = normalize_line_endings(input);
        assert_eq!(normalised.as_ref(), "line1\nline2\nline3");
        assert!(matches!(normalised, Cow::Owned(_)));
    }
}
