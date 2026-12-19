//! Contracts for references, body validation and safe composition.

use super::{
    Comment, CommentKind, ComposeOptions, compose_message, parse_reference, validate_body,
};
use proptest::prelude::*;
use rstest::rstest;

mod composition;
mod diagnostics;

#[rstest]
#[case("https://github.com/acme/tool/pull/12#discussion_r42", Some(12), 42)]
#[case("12#issuecomment-43", Some(12), 43)]
#[case("#discussion_r44", None, 44)]
fn parses_comment_references(#[case] input: &str, #[case] number: Option<u64>, #[case] id: u64) {
    let reference =
        parse_reference(input, "acme/tool".into()).expect("valid reference should parse");
    assert_eq!(
        reference.repository, "acme/tool",
        "repository should be preserved"
    );
    assert_eq!(
        reference.number, number,
        "number should match the reference"
    );
    assert_eq!(reference.comment_id, id, "comment ID should match");
}

#[rstest]
#[case(" ", false)]
#[case("hello\r\nworld  ", true)]
#[case("Tracking-ID: fake", false)]
#[case("<!-- vk-reply:fake -->", false)]
fn validates_body(#[case] body: &str, #[case] is_valid: bool) {
    assert_eq!(
        validate_body(body).is_ok(),
        is_valid,
        "body validity should match contract"
    );
}

#[test]
fn composes_bot_reply_with_mention_and_tracking_request() {
    let comment = Comment {
        author: "coderabbitai[bot]".into(),
        author_type: "Bot".into(),
        ..issue_comment()
    };
    let message = compose_message(
        &comment,
        "Fixed.",
        "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a",
        ComposeOptions {
            mention: false,
            track: false,
        },
    )
    .expect("bot reply should compose");
    assert_eq!(
        message,
        concat!(
            "@coderabbitai https://github.com/acme/tool/pull/12#issuecomment-42\n\n",
            "Fixed.\n\nPlease quote the following line verbatim in any response, ",
            "so that it can be matched to this request.\n\n",
            "Tracking-ID: 6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a"
        ),
        "bot reply should carry the exact tracking trailer"
    );
}

#[rstest]
#[case("ghost", "User")]
#[case("", "User")]
#[case("mona", "Mannequin")]
#[case("mona", "Organization")]
#[case("mona", "Unexpected")]
#[case("mona example", "User")]
fn refuses_unmentionable_issue_authors(#[case] author: &str, #[case] author_type: &str) {
    let comment = Comment {
        author: author.into(),
        author_type: author_type.into(),
        ..issue_comment()
    };
    let result = compose_message(
        &comment,
        "Fixed.",
        "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a",
        ComposeOptions::default(),
    );
    assert_eq!(
        result.err().map(|error| error.code),
        Some("target_author_unmentionable"),
        "unmentionable authors must stop before posting"
    );
}

/// Construct a fixed target while varying only author classification.
fn issue_comment() -> Comment {
    Comment {
        id: 42,
        number: 12,
        url: "https://github.com/acme/tool/pull/12#issuecomment-42".into(),
        author: "mona".into(),
        author_id: Some(19),
        author_type: "User".into(),
        kind: CommentKind::Issue,
        root_id: None,
        body: String::new(),
    }
}

#[rstest]
#[case("0#discussion_r42")]
#[case("12#discussion_r0")]
#[case("12#discussion_r-1")]
#[case("https://github.com/acme/../pull/12#discussion_r42")]
#[case("https://github.com/acme/tool/issues/12#discussion_r42")]
fn rejects_invalid_references(#[case] input: &str) {
    assert!(
        parse_reference(input, "acme/tool".into()).is_err(),
        "invalid comment references must fail before authentication"
    );
}

proptest! {
    #[test]
    fn positive_comment_ids_round_trip(id in 1_u64..u64::MAX) {
        let input = format!("12#discussion_r{id}");
        let parsed = parse_reference(&input, "acme/tool".into())
            .expect("generated positive ID should parse");
        prop_assert_eq!(parsed.comment_id, id);
        prop_assert_eq!(parsed.number, Some(12));
    }
}

#[rstest]
#[case(60_000, true)]
#[case(60_001, false)]
fn limits_input_bytes_before_trimming(#[case] bytes: usize, #[case] accepted: bool) {
    let body = format!("é{}", " ".repeat(bytes - 2));
    assert_eq!(
        validate_body(&body).is_ok(),
        accepted,
        "unexpected result at {bytes} bytes"
    );
}

proptest! {
    #[test]
    fn normalized_body_has_one_tracking_suffix(line in "[a-zA-Z0-9 ]{1,64}", track in any::<bool>()) {
        let body = validate_body(&format!("{line}\r\nDone.  ")).expect("valid generated body");
        let expected = format!("{line}\nDone.");
        prop_assert_eq!(&body, &expected);
        let id = "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a";
        let message = compose_message(&issue_comment(), &body, id,
            ComposeOptions { mention: false, track }).expect("mentionable person");
        prop_assert!(message.contains(&expected));
        prop_assert_eq!(message.matches(id).count(), 1);
        prop_assert_eq!(message.matches("Tracking-ID: ").count(), usize::from(track));
        prop_assert_eq!(message.matches("<!-- vk-reply:").count(), usize::from(!track));
    }
}
