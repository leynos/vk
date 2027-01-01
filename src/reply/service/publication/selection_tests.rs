//! Check listing selection when tracking facts conflict or are missing.
//! Guard the preference for an eligible original over echoes and copies, and
//! require `tracking_id_conflict` only when conflicting tracking facts exist
//! without an eligible original. Reuse the publication fixtures
//! through `use super::*` when `publication/tests.rs` includes this file with
//! `#[path = "selection_tests.rs"] mod selection`.
use super::*;
/// Build a complete listing with echoes, copied text and another thread.
fn candidates(is_inline: bool, include_original: bool) -> Vec<ApiComment> {
    let root = is_inline.then_some(41);
    let exact = "Fixed.\n\n<!-- vk-reply:abc -->";
    let cases = [
        (50, "bot", "Tracking-ID: abc", root),
        (51, "other", exact, root),
        (
            52,
            if is_inline { "writer" } else { "other" },
            exact,
            Some(999),
        ),
        (53, "other", "unrelated abc", root),
    ];
    let mut comments: Vec<_> = cases
        .into_iter()
        .map(|(id, author, body, root_id)| ApiComment {
            comment: Comment {
                id,
                number: 12,
                url: format!("https://github.com/acme/tool/pull/12#issuecomment-{id}"),
                author: author.into(),
                mention_name: author.into(),
                author_id: Some(19),
                author_type: crate::reply::core::AuthorKind::User,
                kind: if is_inline {
                    CommentKind::Inline
                } else {
                    CommentKind::Issue
                },
                root_id,
                body: body.into(),
            },
            created_at: "2026-12-12T10:11:12Z".into(),
        })
        .collect();
    if include_original {
        comments.push(ApiComment {
            comment: Comment {
                id: 99,
                number: 12,
                url: "https://github.com/acme/tool/pull/12#issuecomment-99".into(),
                author: "writer".into(),
                mention_name: "writer".into(),
                author_id: Some(17),
                author_type: crate::reply::core::AuthorKind::User,
                kind: if is_inline {
                    CommentKind::Inline
                } else {
                    CommentKind::Issue
                },
                root_id: root,
                body: exact.into(),
            },
            created_at: "2026-12-12T10:11:12Z".into(),
        });
    }
    comments
}

proptest! {
    #[test]
    fn duplicate_selection_respects_writer_and_thread(
        is_inline in any::<bool>(),
        include_original in any::<bool>(),
        order in any::<[u16; 5]>(),
        include_conflicts in any::<bool>(),
    ) {
        let target = intent_target(is_inline);
        let input = RunInput {
            reference: super::super::super::Reference {
                repository: "acme/tool".into(), number: Some(12), comment_id: 42,
                kind: target.kind,
            },
            body: "Fixed.".into(), tracking_id: "abc".into(),
            explicit_tracking_id: true, options: crate::reply::ComposeOptions::default(),
            dry_run: false,
        };
        let intent = Intent {
            input: &input, target: &target,
            body: "Fixed.\n\n<!-- vk-reply:abc -->",
            login: "writer", observed_at: None,
        };
        let mut ranked: Vec<_> = order.into_iter()
            .zip(candidates(is_inline, include_original))
            .filter(|(_, candidate)| include_conflicts || candidate.comment.id == 99)
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        let comments = ranked.into_iter().map(|(_, candidate)| candidate).collect();
        let selection = intent.select(comments, Some("writer"));
        if include_original {
            let found = selection.expect("complete listing should succeed")
                .expect("eligible original should win");
            prop_assert_eq!(found.comment.id, 99, "echoes and copies cannot win");
        } else if !include_conflicts {
            prop_assert!(matches!(selection, Ok(None)), "absence must allow a fresh write");
        } else {
            prop_assert!(matches!(selection, Err(error) if error.code == "tracking_id_conflict"),
                "carriers without a matching original must be a conflict");
        }
    }
}
