//! Exercise the review printer with literal Markdown, HTML and mixed endings.
//!
//! These cases reuse the parent printer fixtures and complement its field
//! filtering checks by comparing the rendered review body.

use super::*;

#[rstest]
#[case("See <https://example.com>.", "<https://example.com>")]
#[case("Email <mona@example.com>.", "<mona@example.com>")]
#[case(
    r#"[label](<https://example.com> "example](title")"#,
    "https://example.com"
)]
#[case("[label](<https://example.com/](path>)", "https://example.com/](path")]
#[case(
    "See [the guide][guide].\n\n[guide]: <https://example.com/docs>",
    "https://example.com/docs"
)]
#[case(
    "[guide]: <https://example.com/docs>\n\nSee [guide] and `X<T>`.",
    "https://example.com/docs"
)]
#[case(
    "[guide]: <https://example.com/first>\n[guide]: <https://example.com/second>\n\nSee [guide].",
    "https://example.com/second"
)]
#[case(
    "[guide]: <https://example.com/first>\n[guide]:\n  <https://example.com/second>\n\nSee [guide].",
    "https://example.com/second"
)]
#[case(
    "[guide]: <https://example.com/first>\n[guide]: <https://example.com/second>\n  \"a multiline\n  text <title>\"\n\nSee [guide].",
    "<title>"
)]
#[case(
    "[guide]: <https://example.com/first>\n[guide\n]: <https://example.com/second>\n\nSee [guide].",
    "https://example.com/second"
)]
#[case(
    "> [guide]: <https://example.com/first>\n> [guide]:\n> <https://example.com/second>\n\nSee [guide].",
    "https://example.com/second"
)]
#[case("[label](<https://example.com>)", "https://example.com")]
#[case("```\nfirst\n\n\nlast\n```", "first\n\n\nlast")]
#[case("    first\n\n\n    last", "first\n\n\nlast")]
fn review_preserves_markdown_literals(#[case] body: &str, #[case] expected: &str) {
    let mut out = Vec::new();
    let comment = diff_comment(body, "https://example.com/review");
    write_formattable(&mut out, &MadSkin::default(), &comment).expect("write comment");
    let plain = strip_ansi_codes(&String::from_utf8(out).expect("UTF-8 review"));
    let text = plain
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains(expected), "expected {expected:?} in {text:?}");
}

#[test]
fn review_collapses_details_inside_html_after_a_reference_definition() {
    let body = concat!(
        "[guide]: /guide\n\n",
        "<div>\n[aside]: <details>\n",
        "<summary>Summary</summary>\n",
        "hidden content\n</details>\n</div>\n",
    );
    let mut out = Vec::new();
    let comment = diff_comment(body, "https://example.com/review");
    write_formattable(&mut out, &MadSkin::default(), &comment).expect("write comment");
    let plain = strip_ansi_codes(&String::from_utf8(out).expect("UTF-8 review"));
    assert!(
        plain.contains("Summary"),
        "summary must stay visible: {plain:?}"
    );
    assert!(
        !plain.contains("hidden content"),
        "details body must stay hidden: {plain:?}"
    );
}

#[test]
fn review_preserves_crlf_paragraphs_and_code() {
    let render = |body: &str| {
        let mut out = Vec::new();
        let comment = diff_comment(body, "https://example.com/review");
        write_formattable(&mut out, &MadSkin::default(), &comment).expect("render review");
        String::from_utf8(out).expect("UTF-8 review")
    };
    let markdown = "**first**\n\n```\ncode\n```\n\nlast\rfield";
    let expected = render(markdown);
    assert!(
        expected.contains("last�field"),
        "neutralize lone CR: {expected:?}"
    );
    assert_eq!(
        render(&markdown.replace('\n', "\r\n")),
        expected,
        "CRLF must preserve the same rendered Markdown as LF"
    );
}
