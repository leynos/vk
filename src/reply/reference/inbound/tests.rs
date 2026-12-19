//! Generate safe and unsafe repository paths independently of the URL parser.

use proptest::prelude::*;

use super::{RepositoryParts, is_valid_repository, parse_reference, validate_repository};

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
        let parts = RepositoryParts { owner: &owner, name: &name };
        prop_assert!(is_valid_repository(parts));
        let input = format!("{owner}/{name}");
        let repository = validate_repository(&input).expect("generated legal repository");
        prop_assert_eq!(&repository, &input);
        prop_assert_eq!(repository.matches('/').count(), 1);
        for segment in repository.split('/') {
            prop_assert!(!matches!(segment, "" | "." | ".."));
            prop_assert!(segment.is_ascii());
            prop_assert!(!segment.contains(['/', '\\']));
        }
        let reference = parse_reference("#issuecomment-42", repository.as_str().into())
            .expect("the inbound adapter accepts valid repository paths");
        prop_assert_eq!(reference.repository, repository);
    }

    #[test]
    fn rejects_bad_segments_on_either_side(
        valid in "[A-Za-z0-9-]{1,39}",
        invalid in invalid_component(),
    ) {
        for (owner, name) in [(&valid, &invalid), (&invalid, &valid)] {
            let parts = RepositoryParts { owner, name };
            prop_assert!(!is_valid_repository(parts));
            let input = format!("{owner}/{name}");
            prop_assert!(validate_repository(&input).is_err());
            prop_assert!(parse_reference("#issuecomment-42", input.as_str().into()).is_err());
        }
    }
}
