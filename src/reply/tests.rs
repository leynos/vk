//! Contracts for references, body validation and safe composition.

use super::{
    Comment, CommentKind, ComposeOptions, compose_message, parse_reference, validate_body,
};
use crate::identifiers::{test_comment_id as cid, test_resource_number as rn};
use proptest::prelude::*;
use rstest::rstest;

#[rstest]
#[case(None, None)]
#[case(Some(""), None)]
#[case(Some("bad login"), None)]
#[case(Some("mona-cat_octo"), Some("mona-cat_octo"))]
#[case(Some("review-bot[bot]"), Some("review-bot[bot]"))]
fn parses_comment_author_at_boundary(#[case] raw: Option<&str>, #[case] expected: Option<&str>) {
    let login = crate::reply::core::Login::parse_author(raw);
    assert_eq!(
        login.as_str(),
        expected,
        "only validated author logins may be carried"
    );
}

#[rstest]
#[case::ordinary(Some("writer"), Some("writer"))]
#[case::managed_user(Some("mona-cat_octo"), Some("mona-cat_octo"))]
#[case::missing(None, None)]
#[case::bot_suffix(Some("writer[bot]"), None)]
#[case::invalid(Some("bad login"), None)]
#[case::max_len(
    Some(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    ),
    Some(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    )
)]
#[case::too_long(
    Some(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    ),
    None
)]
fn parses_posting_identity_once(#[case] raw: Option<&str>, #[case] expected: Option<&str>) {
    let login = crate::reply::core::Login::parse_identity(raw);
    assert_eq!(
        login.as_str(),
        expected,
        "posting identity must retain its strict rule"
    );
}

#[rstest]
#[case::accepted(100, true)]
#[case::rejected(101, false)]
fn login_constructors_enforce_byte_limit(#[case] length: usize, #[case] accepted: bool) {
    let input = "a".repeat(length);
    for login in [
        crate::reply::core::Login::parse_author(Some(&input)),
        crate::reply::core::Login::parse_identity(Some(&input)),
    ] {
        assert_eq!(
            login.as_str().is_some(),
            accepted,
            "a {length}-byte login must have the expected validation result"
        );
    }
}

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
        reference.repository.to_string(),
        "acme/tool",
        "repository should be preserved"
    );
    assert_eq!(
        reference
            .number
            .map(crate::identifiers::ResourceNumber::get),
        number,
        "number should match the reference"
    );
    assert_eq!(reference.comment_id.get(), id, "comment ID should match");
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
        author_type: crate::reply::core::AuthorKind::Bot,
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

/// Paired REST author fields that determine whether a mention is safe.
struct AuthorCase {
    /// Login returned by GitHub.
    login: &'static str,
    /// REST user type returned by GitHub.
    user_type: &'static str,
}

#[rstest]
#[case(AuthorCase { login: "ghost", user_type: "User" })]
#[case(AuthorCase { login: "", user_type: "User" })]
#[case(AuthorCase { login: "mona", user_type: "Mannequin" })]
#[case(AuthorCase { login: "mona", user_type: "Organization" })]
#[case(AuthorCase { login: "mona", user_type: "Unexpected" })]
#[case(AuthorCase { login: "mona example", user_type: "User" })]
fn refuses_unmentionable_issue_authors(#[case] author: AuthorCase) {
    let comment = Comment {
        author: author.login.into(),
        author_type: crate::reply::api::author_kind(author.login, author.user_type),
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
        id: cid(42),
        number: rn(12),
        url: "https://github.com/acme/tool/pull/12#issuecomment-42".into(),
        author: "mona".into(),
        author_id: Some(19),
        author_type: crate::reply::core::AuthorKind::User,
        kind: CommentKind::Issue,
        root_id: None,
        body: String::new(),
    }
}

#[rstest]
#[case("0#discussion_r42")]
#[case("12#discussion_r0")]
#[case("12#discussion_r-1")]
#[case("2147483648#discussion_r42")]
#[case("https://github.com/acme/tool/pull/2147483648#discussion_r42")]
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
        prop_assert_eq!(parsed.comment_id.get(), id);
        prop_assert_eq!(parsed.number, Some(rn(12)));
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

/// A supplied tracking ID can also appear as ordinary text in the body.
const SUPPLIED_ID: &str = "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a";

#[rstest]
#[case(false, "<!-- vk-reply:")]
#[case(true, "Tracking-ID: ")]
fn preserves_quoted_tracking_id(#[case] track: bool, #[case] marker: &str) {
    let source = format!("Investigate {SUPPLIED_ID}.");
    let body = validate_body(&source).expect("a bare UUID is ordinary prose");
    let message = compose_message(
        &issue_comment(),
        &body,
        SUPPLIED_ID,
        ComposeOptions {
            mention: false,
            track,
        },
    )
    .expect("the caller may quote the supplied identifier");
    assert!(
        message.contains(&source),
        "the quoted UUID must survive composition"
    );
    assert_eq!(
        message.matches(SUPPLIED_ID).count(),
        2,
        "one quoted and one generated occurrence"
    );
    assert_eq!(
        message.matches(&format!("{marker}{SUPPLIED_ID}")).count(),
        1,
        "exactly one generated field"
    );
}

/// Include Unicode scalar values and newlines while keeping a nonempty body.
fn valid_body_text() -> impl Strategy<Value = String> {
    let unicode = prop::collection::vec(
        prop_oneof![
            5 => any::<char>().prop_filter("safe body character", |ch| !ch.is_control()),
            1 => Just('\n'),
        ],
        0..80,
    )
    .prop_map(|chars| {
        format!(
            "Start{}End\r\nTail  ",
            chars.into_iter().collect::<String>()
        )
    });
    prop_oneof![4 => unicode, 1 => Just(format!("Quoted UUID: {SUPPLIED_ID}"))]
        .prop_filter("exclude reserved tracking syntax", |source| {
            validate_body(source).is_ok()
        })
}

/// Vary the target surface and the two independent bot signals.
fn composition_target(is_inline: bool, author_case: u8) -> Comment {
    let (author, author_type) = match author_case {
        0 => ("mona", "User"),
        1 => ("coderabbitai[bot]", "Bot"),
        _ => ("mona[bot]", "User"),
    };
    let mut target = issue_comment();
    target.author = author.into();
    target.author_type = crate::reply::api::author_kind(author, author_type);
    if is_inline {
        target.kind = CommentKind::Inline;
        target.root_id = Some(cid(41));
        target.url = "https://github.com/acme/tool/pull/12#discussion_r42".into();
    }
    target
}

proptest! {
    #[test]
    fn composition_preserves_unicode_body_and_one_suffix(
        source in valid_body_text(),
        is_inline in any::<bool>(),
        author_case in 0_u8..3,
        mention in any::<bool>(),
        track in any::<bool>(),
    ) {
        let body = validate_body(&source).expect("generated body has a valid nonempty suffix");
        let target = composition_target(is_inline, author_case);
        let options = ComposeOptions { mention: is_inline && mention, track };
        let id = SUPPLIED_ID;
        let message = compose_message(&target, &body, id, options)
            .expect("generated target has a mentionable author");
        let author = target.author.as_str().expect("generated author has a login");
        let mention_name = author.strip_suffix("[bot]").unwrap_or(author);
        let prefix = if is_inline {
            if options.mention { format!("@{mention_name}\n\n") } else { String::new() }
        } else {
            format!("@{mention_name} {}\n\n", target.url)
        };
        let request = track || (!is_inline && target.is_bot());
        let suffix = if request {
            format!(concat!("Please quote the following line verbatim in any response, ",
                "so that it can be matched to this request.\n\nTracking-ID: {}"), id)
        } else {
            format!("<!-- vk-reply:{id} -->")
        };
        prop_assert!(message.starts_with(&prefix), "missing target-specific prefix");
        prop_assert!(message.contains(&body), "body must remain contiguous after normalization");
        prop_assert!(message.ends_with(&suffix), "wrong tracking placement");
        let trailers = message.lines().filter(|line| line.starts_with("Tracking-ID:")).count();
        let markers = message.matches("<!-- vk-reply:").count();
        prop_assert_eq!(trailers + markers, 1, "exactly one generated tracking field");
        prop_assert_eq!(message, format!("{prefix}{body}\n\n{suffix}"),
            "composition must contain only the mandated parts");
    }
}
