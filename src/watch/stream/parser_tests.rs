//! Tests for the server-sent events parser.

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use rstest::rstest;

use super::{Frame, FrameTooLarge, Item, MAX_FRAME_BYTES, Parser};

/// An event item with the given fields.
fn event(event: &str, data: &str) -> Item {
    Item::Event(Frame {
        event: event.to_owned(),
        data: data.to_owned(),
    })
}

/// Feed `stream` cut at `cuts` and collect every item.
fn parse_in_pieces(stream: &[u8], cuts: &[usize]) -> Result<Vec<Item>, FrameTooLarge> {
    let mut parser = Parser::default();
    let mut items = Vec::new();
    let mut start = 0;
    let ends = cuts.iter().copied().chain([stream.len()]);
    for end in ends {
        let bounded_end = end.clamp(start, stream.len());
        items.extend(parser.feed(stream.get(start..bounded_end).unwrap_or_default())?);
        start = bounded_end;
    }
    Ok(items)
}

#[rstest]
#[case::event_and_data(
    "event: head\ndata: {\"a\":1}\n\n",
    vec![event("head", "{\"a\":1}")]
)]
#[case::no_space_after_colon("event:head\ndata:x\n\n", vec![event("head", "x")])]
#[case::only_one_space_is_removed("data:  x\n\n", vec![event("", " x")])]
#[case::data_lines_join("data: a\ndata: b\n\n", vec![event("", "a\nb")])]
#[case::empty_data_line_still_dispatches("data\n\n", vec![event("", "")])]
#[case::event_without_data("event: github.stream.end\n\n", vec![event("github.stream.end", "")])]
#[case::heartbeat(": keep-alive\n\n", vec![Item::Comment])]
#[case::bare_colon(":\n", vec![Item::Comment])]
#[case::id_and_retry_are_ignored("id: 7\nretry: 100\ndata: x\n\n", vec![event("", "x")])]
#[case::unknown_field_is_ignored("mystery: 1\ndata: x\n\n", vec![event("", "x")])]
#[case::crlf("event: a\r\ndata: 1\r\n\r\n", vec![event("a", "1")])]
#[case::cr_only("event: a\rdata: 1\r\r", vec![event("a", "1")])]
#[case::blank_lines_dispatch_nothing("\n\n\n", vec![])]
#[case::unfinished_frame_is_withheld("event: a\ndata: 1\n", vec![])]
#[case::fields_do_not_leak_into_the_next_frame(
    "event: a\ndata: 1\n\ndata: 2\n\n",
    vec![event("a", "1"), event("", "2")]
)]
#[case::leading_byte_order_mark_is_dropped(
    "\u{feff}event: github.stream.end\n\n",
    vec![event("github.stream.end", "")]
)]
#[case::later_byte_order_mark_is_kept("data: \u{feff}x\n\n", vec![event("", "\u{feff}x")])]
#[case::invalid_utf8_is_replaced("data: \u{fffd}\n\n", vec![event("", "\u{fffd}")])]
fn frames_are_read_as_the_format_defines(#[case] stream: &str, #[case] expected: Vec<Item>) {
    assert_eq!(
        parse_in_pieces(stream.as_bytes(), &[]),
        Ok(expected.clone()),
        "unexpected items for {stream:?}"
    );
    // The first cuts fall inside a leading byte-order mark when there is one.
    assert_eq!(
        parse_in_pieces(stream.as_bytes(), &[1, 2]),
        Ok(expected),
        "unexpected items for {stream:?} cut after its first bytes"
    );
}

#[test]
fn bytes_that_are_not_utf8_do_not_stop_the_stream() {
    let items = parse_in_pieces(b"data: \xff\n\ndata: ok\n\n", &[]);
    assert_eq!(
        items,
        Ok(vec![event("", "\u{fffd}"), event("", "ok")]),
        "a damaged event is delivered damaged and the next one intact"
    );
}

#[rstest]
#[case::one_long_line(format!("data: {}", "x".repeat(MAX_FRAME_BYTES)))]
#[case::many_data_lines("data: 0123456789abcdef\n".repeat(4096))]
#[case::endless_comment(format!(":{}", "x".repeat(MAX_FRAME_BYTES + 1)))]
fn an_oversized_frame_is_refused(#[case] stream: String) {
    assert_eq!(
        parse_in_pieces(stream.as_bytes(), &[100, 5000]),
        Err(FrameTooLarge),
        "a frame that never ends must not be buffered without limit"
    );
}

#[test]
fn a_frame_at_the_bound_is_accepted_and_the_bound_applies_per_frame() {
    let payload = "x".repeat(MAX_FRAME_BYTES - "data: ".len());
    let stream = format!("data: {payload}\n\n").repeat(3);
    let items = parse_in_pieces(stream.as_bytes(), &[]).expect("each frame fits");
    assert_eq!(
        items.len(),
        3,
        "earlier frames do not count against later ones"
    );
}

/// Streams built from the pieces a real stream is made of, in any order.
fn streams() -> impl Strategy<Value = Vec<u8>> {
    let piece = prop_oneof![
        Just("event: com.github.pull_request.head.changed.v1".to_owned()),
        Just("data: {\"conclusion\":\"success\"}".to_owned()),
        Just("data:".to_owned()),
        Just(": heartbeat".to_owned()),
        Just("id: 42".to_owned()),
        Just(String::new()),
        Just("data: caf\u{e9} \u{1f600}".to_owned()),
        "[a-z:]{0,12}",
    ];
    let ending = prop_oneof![Just("\n"), Just("\r\n"), Just("\r")];
    prop::collection::vec((piece, ending), 0..24).prop_map(|lines| {
        lines
            .into_iter()
            .flat_map(|(line, terminator)| format!("{line}{terminator}").into_bytes())
            .collect()
    })
}

proptest! {
    /// `INV-frame`: the items do not depend on where the chunks were cut,
    /// including inside a CRLF pair or a multi-byte character.
    #[test]
    fn chunking_never_changes_what_is_parsed(
        stream in streams(),
        mut cuts in prop::collection::vec(0_usize..400, 0..12),
    ) {
        cuts.sort_unstable();
        let whole = parse_in_pieces(&stream, &[]);
        let pieces = parse_in_pieces(&stream, &cuts);
        prop_assert_eq!(&pieces, &whole, "cuts {:?} changed the result", cuts);
        let bytewise: Vec<usize> = (0..stream.len()).collect();
        prop_assert_eq!(parse_in_pieces(&stream, &bytewise), whole, "byte-at-a-time differs");
    }
}

#[test]
fn generated_streams_contain_events_and_heartbeats() {
    // Non-vacuity: the property above would hold trivially if the generator
    // never produced a complete frame or a comment.
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let (mut events, mut comments, mut split_pairs) = (0_usize, 0_usize, 0_usize);
    for _ in 0..200 {
        let stream = streams()
            .new_tree(&mut runner)
            .expect("strategy generates")
            .current();
        let items = parse_in_pieces(&stream, &[]).expect("generated frames are small");
        events += items
            .iter()
            .filter(|item| matches!(item, Item::Event(_)))
            .count();
        comments += items.iter().filter(|item| **item == Item::Comment).count();
        split_pairs += stream.windows(2).filter(|pair| pair == b"\r\n").count();
    }
    assert!(
        events > 100 && comments > 100 && split_pairs > 100,
        "generator is too thin: {events} events, {comments} comments, {split_pairs} CRLF pairs"
    );
}
