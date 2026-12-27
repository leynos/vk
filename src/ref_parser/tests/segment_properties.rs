//! Exercise repository segments through short references and resource URLs.

use proptest::prelude::*;
use url::Url;

use super::{VkError, parse_pr_reference, parse_repo_str};

/// Safe examples include punctuation and the `.git` suffix spelling.
fn safe_segment() -> impl Strategy<Value = String> {
    "[A-Za-z0-9_-][A-Za-z0-9._-]{0,16}"
}

/// Mix structural dot segments with characters that cannot name a path segment.
fn unsafe_segment() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just(".".to_owned()),
        Just("..".to_owned()),
        (
            "[A-Za-z0-9_-]{0,8}",
            prop::sample::select(vec!['/', '?', '#', '%', ' ', '\\', 'é', '東']),
            "[A-Za-z0-9_-]{0,8}"
        )
            .prop_map(|(before, invalid, after)| format!("{before}{invalid}{after}")),
    ]
}

/// Build a URL using path-segment encoding so delimiters remain in the segment.
fn resource_url(owner: &str, name: &str) -> Url {
    let mut url = Url::parse("https://github.com").expect("fixed GitHub origin");
    url.path_segments_mut()
        .expect("origin accepts path segments")
        .extend([owner, name, "pull", "7"]);
    url
}

proptest! {
    #[test]
    fn safe_segments_round_trip(owner in safe_segment(), name in safe_segment()) {
        let expected_name = name.strip_suffix(".git").unwrap_or(&name);
        prop_assume!(!expected_name.is_empty());
        let short = parse_repo_str(&format!("{owner}/{name}"))
            .expect("safe short repository is valid");
        let (from_url, number) = parse_pr_reference(resource_url(&owner, &name).as_str(), None)
            .expect("safe resource URL is valid");
        let from_url = from_url.expect("an explicit URL always supplies a repository");

        prop_assert_eq!(&short.owner, &owner, "short owner must round-trip");
        prop_assert_eq!(&short.name, expected_name, "short name must round-trip");
        prop_assert_eq!(&from_url.owner, &short.owner, "URL owner must agree with short form");
        prop_assert_eq!(&from_url.name, &short.name, "URL name must agree with short form");
        prop_assert_eq!(number, 7, "resource number must round-trip");
    }

    #[test]
    fn unsafe_owner_is_rejected(owner in unsafe_segment(), name in safe_segment()) {
        let short = format!("{owner}/{name}");
        prop_assert!(parse_repo_str(&short).is_none(), "unsafe short owner: {short:?}");
        let url = resource_url(&owner, &name);
        prop_assert!(
            matches!(parse_pr_reference(url.as_str(), None), Err(VkError::InvalidRef)),
            "unsafe URL owner: {url}"
        );
    }

    #[test]
    fn unsafe_name_is_rejected(owner in safe_segment(), name in unsafe_segment()) {
        let short = format!("{owner}/{name}");
        prop_assert!(parse_repo_str(&short).is_none(), "unsafe short name: {short:?}");
        let url = resource_url(&owner, &name);
        prop_assert!(
            matches!(parse_pr_reference(url.as_str(), None), Err(VkError::InvalidRef)),
            "unsafe URL name: {url}"
        );
    }
}
