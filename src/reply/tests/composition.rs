//! Message contracts for each combination of target, mention and tracking.

use super::{Comment, CommentKind, ComposeOptions, compose_message, issue_comment};
use rstest::rstest;

/// A fixed identifier removes randomness from the composition contract.
const ID: &str = "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a";

/// Check uniqueness and retention before normalizing fixture data for snapshots.
fn composed(target: &Comment, options: ComposeOptions) -> String {
    let body = "A multiline\nfixture with `literal $text`.";
    let message = compose_message(target, body, ID, options).expect("valid target");
    assert_eq!(message.matches(ID).count(), 1, "use one correlation ID");
    assert_eq!(message.matches(body).count(), 1, "retain the literal body");
    assert!(!message.contains("[bot]"), "strip the suffix for mentions");
    message
        .replace(&target.url, "<permalink>")
        .replace("@mona", "@<author>")
        .replace(body, "<body>")
        .replace(ID, "<uuid>")
}

/// Inline replies may address a later comment, even when posted to the root.
fn nested_comment() -> Comment {
    Comment {
        kind: CommentKind::Inline,
        root_id: Some(41),
        url: "https://github.com/acme/tool/pull/12#discussion_r42".into(),
        author: "mona[bot]".into(),
        mention_name: "mona".into(),
        author_type: crate::reply::core::AuthorKind::Bot,
        ..issue_comment()
    }
}

#[rstest]
#[case::type_only(("mona", "Bot"))]
#[case::suffix_only(("mona[bot]", "User"))]
#[case::both(("mona[bot]", "Bot"))]
fn either_bot_signal_requires_tracking(#[case] author: (&str, &str)) {
    let (login, kind) = author;
    let bot = Comment {
        author: login.into(),
        mention_name: login.strip_suffix("[bot]").unwrap_or(login).into(),
        author_type: crate::reply::core::author_kind(
            true,
            kind == "Bot" || login.ends_with("[bot]"),
        ),
        ..issue_comment()
    };
    assert!(bot.is_bot(), "either bot signal requires a visible trailer");
    let message = composed(&bot, ComposeOptions::default());
    assert!(
        message.contains("Tracking-ID:"),
        "tracking is mandatory for a bot"
    );
}

#[test]
fn top_level_replies() {
    let person = issue_comment();
    let bot = Comment {
        author: "mona[bot]".into(),
        mention_name: "mona".into(),
        author_type: crate::reply::core::AuthorKind::Bot,
        ..issue_comment()
    };
    let cases = [
        ("person", &person, false),
        ("person with tracking", &person, true),
        ("bot", &bot, false),
    ];
    let replies = cases.map(|(name, target, track)| {
        let message = composed(
            target,
            ComposeOptions {
                mention: false,
                track,
            },
        );
        assert_eq!(
            message.contains("Tracking-ID:"),
            track || target.is_bot(),
            "wrong trailer for {name}"
        );
        format!("--- {name} ---\n{message}")
    });
    insta::assert_snapshot!(replies.join("\n"), @r"
    --- person ---
    @<author> <permalink>

    <body>

    <!-- vk-reply:<uuid> -->
    --- person with tracking ---
    @<author> <permalink>

    <body>

    Please quote the following line verbatim in any response, so that it can be matched to this request.

    Tracking-ID: <uuid>
    --- bot ---
    @<author> <permalink>

    <body>

    Please quote the following line verbatim in any response, so that it can be matched to this request.

    Tracking-ID: <uuid>
    ");
}

#[test]
fn inline_replies() {
    let target = nested_comment();
    let cases = [
        ("default", false, false),
        ("mention", true, false),
        ("tracking", false, true),
        ("mention and tracking", true, true),
    ];
    let replies = cases.map(|(name, mention, track)| {
        let message = composed(&target, ComposeOptions { mention, track });
        assert_eq!(message.contains('@'), mention, "wrong mention for {name}");
        assert_eq!(
            message.contains("Tracking-ID:"),
            track,
            "wrong trailer for {name}"
        );
        assert!(
            !message.contains("<permalink>"),
            "a thread already supplies context"
        );
        format!("--- {name} ---\n{message}")
    });
    insta::assert_snapshot!(replies.join("\n"), @r"
    --- default ---
    <body>

    <!-- vk-reply:<uuid> -->
    --- mention ---
    @<author>

    <body>

    <!-- vk-reply:<uuid> -->
    --- tracking ---
    <body>

    Please quote the following line verbatim in any response, so that it can be matched to this request.

    Tracking-ID: <uuid>
    --- mention and tracking ---
    @<author>

    <body>

    Please quote the following line verbatim in any response, so that it can be matched to this request.

    Tracking-ID: <uuid>
    ");
}
