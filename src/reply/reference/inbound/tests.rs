//! Generate safe and unsafe repository paths independently of the URL parser.

use proptest::prelude::*;

use super::parse_reference;
use crate::repo_slug::RepoSlug;
use rstest::rstest;

#[rstest]
#[case::managed_user("mona-cat_octo/project")]
#[case::ordinary("acme/project")]
fn accepts_path_safe_repository_owners(#[case] repository: &str) {
    let reference = parse_reference("#issuecomment-42", repository.into())
        .expect("valid owner must remain usable for replies");
    assert_eq!(
        reference.repository.to_string(),
        repository,
        "repository owner must be preserved"
    );
}

/// Include traversal by itself, plus embedded separators, controls and Unicode.
/// The surrounding legal text shrinks independently of the offending character.
fn invalid_component() -> impl Strategy<Value = String> {
    let forbidden = prop::sample::select(vec![
        '/', '\\', '%', '?', '#', ' ', '\0', '\n', '\u{7f}', 'é', '東', '🦀',
    ]);
    prop_oneof![
        Just(String::new()),
        Just(".".to_owned()),
        Just("..".to_owned()),
        ("[a-z0-9-]{0,12}", forbidden, "[A-Z0-9-]{0,12}")
            .prop_map(|(prefix, bad, suffix)| format!("{prefix}{bad}{suffix}")),
    ]
}

proptest! {
    #[test]
    fn valid_segments_round_trip(
        owner in "[a-zA-Z0-9-]{1,39}",
        name in "[._-]?[a-zA-Z0-9_-][a-zA-Z0-9_.-]{0,95}",
    ) {
        prop_assert!(RepoSlug::new(&owner, &name).is_some());
        let input = format!("{owner}/{name}");
        let repository = RepoSlug::parse(&input).expect("generated legal repository");
        let text = repository.to_string();
        prop_assert_eq!(&text, &input);
        prop_assert_eq!(text.matches('/').count(), 1);
        for segment in text.split('/') {
            prop_assert!(!matches!(segment, "" | "." | ".."));
            prop_assert!(segment.is_ascii());
            prop_assert!(!segment.contains(['/', '\\']));
        }
        let reference = parse_reference("#issuecomment-42", input.as_str().into())
            .expect("the inbound adapter accepts valid repository paths");
        prop_assert_eq!(reference.repository, repository);
    }

    #[test]
    fn rejects_bad_segments_on_either_side(
        valid in "[A-Za-z0-9-]{1,39}",
        invalid in invalid_component(),
    ) {
        for (owner, name) in [(&valid, &invalid), (&invalid, &valid)] {
            prop_assert!(RepoSlug::new(owner, name).is_none());
            let input = format!("{owner}/{name}");
            prop_assert!(RepoSlug::parse(&input).is_none());
            prop_assert!(parse_reference("#issuecomment-42", input.as_str().into()).is_err());
        }
    }
}
