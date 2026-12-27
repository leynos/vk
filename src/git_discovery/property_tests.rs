//! Check Git fetch and remote discovery invariants over generated inputs.
//!
//! These parser properties need no repository or Git process. The byte-cap
//! cases exercise the separate bounded file and pipe readers directly.

use super::{
    MAX_FETCH_BYTES, MAX_GIT_BYTES, fetch_head, fetch_remote, read_stream, remote_repository,
    valid_fetch_ref, valid_fetch_segment,
};
use cap_std::{ambient_authority, fs::Dir};
use proptest::prelude::*;
use rstest::rstest;
use std::io;

/// Produce a nonempty ref segment with no Git-reserved characters.
fn safe_segment() -> impl Strategy<Value = String> {
    "[A-Za-z0-9_-]{1,12}"
}

/// Generate exact GitHub hosts and near misses in both URL and scp remotes.
fn remote_host() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "github.com",
        "GitHub.COM",
        "GITHUB.com",
        "othergithub.com",
        "github.com.evil",
        "github-com.example",
    ])
}

/// State the forbidden segment syntax independently of the parser under test.
fn has_reserved_syntax(segment: &str) -> bool {
    segment.is_empty()
        || segment.starts_with('.')
        || segment.contains("..")
        || segment.as_bytes().ends_with(b".lock")
        || segment.contains("@{")
        || segment.contains('/')
        || segment.bytes().any(|byte| {
            matches!(
                byte,
                0..=b' ' | 127 | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\'
            )
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn accepted_segment_has_no_reserved_bytes(segment in any::<String>()) {
        if valid_fetch_segment(&segment) {
            prop_assert!(
                !has_reserved_syntax(&segment),
                "accepted reserved segment syntax: {segment:?}"
            );
        }
    }

    #[test]
    fn generated_safe_segment_is_accepted(segment in safe_segment()) {
        prop_assert!(valid_fetch_segment(&segment), "rejected safe segment: {segment:?}");
        prop_assert!(valid_fetch_ref(&segment), "rejected safe ref: {segment:?}");
    }

    #[test]
    fn accepted_ref_has_safe_segments(name in any::<String>()) {
        if valid_fetch_ref(&name) {
            prop_assert!(!name.ends_with('.'), "accepted trailing dot: {name:?}");
            prop_assert!(!name.contains("@{"), "accepted reflog syntax: {name:?}");
            prop_assert!(
                name.split('/').all(|segment| !has_reserved_syntax(segment)),
                "accepted unsafe ref segment: {name:?}"
            );
        }
    }

    #[test]
    fn only_exact_github_hosts_yield_repositories(
        owner in safe_segment(),
        repo in safe_segment(),
        host in remote_host(),
        scp in any::<bool>(),
        userinfo in any::<bool>(),
    ) {
        let remote = if scp {
            let authority = if userinfo { format!("git@{host}") } else { host.to_owned() };
            format!("{authority}:{owner}/{repo}.git")
        } else {
            let authority = if userinfo { format!("reader@{host}") } else { host.to_owned() };
            format!("https://{authority}/{owner}/{repo}.git")
        };
        let found = remote_repository(&remote);
        let is_github = host.eq_ignore_ascii_case("github.com");
        prop_assert_eq!(
            found.is_some(),
            is_github,
            "wrong host decision for {:?}",
            remote
        );
        if let Some(found) = found {
            prop_assert_eq!(&found.owner, &owner, "wrong discovered owner");
            prop_assert_eq!(&found.name, &repo, "wrong discovered repository");
        }
    }

    #[test]
    fn quoted_noncanonical_fetch_cannot_select_a_repository(
        name in safe_segment(),
        owner in safe_segment(),
        repo in safe_segment(),
    ) {
        let line = format!(
            "deadbeef\t\t'{name}' of https://github.com/{owner}/{repo}.git"
        );
        let selected = fetch_remote(&line).and_then(remote_repository);
        prop_assert!(selected.is_none(), "noncanonical fetch selected {selected:?}");
    }

    #[test]
    fn canonical_quoted_fetch_selects_only_its_remote(
        name in safe_segment(),
        owner in safe_segment(),
        repo in safe_segment(),
    ) {
        let line = format!(
            "deadbeef\t\t'refs/heads/{name}' of https://github.com/{owner}/{repo}.git"
        );
        let selected = fetch_remote(&line).and_then(remote_repository);
        prop_assert!(selected.is_some(), "canonical fetch was not selected");
        let selected = selected.expect("the property established a selected repository");
        prop_assert_eq!(&selected.owner, &owner, "wrong fetched owner");
        prop_assert_eq!(&selected.name, &repo, "wrong fetched repository");
    }
}

#[rstest]
#[case::safe(MAX_FETCH_BYTES - 1, false)]
#[case::at_cap(MAX_FETCH_BYTES, false)]
#[case::overflow(MAX_FETCH_BYTES + 1, true)]
fn fetch_head_enforces_the_byte_cap(
    #[case] size: usize,
    #[case] should_fail: bool,
) -> io::Result<()> {
    let sandbox = tempfile::tempdir()?;
    let dir = Dir::open_ambient_dir(sandbox.path(), ambient_authority())?;
    dir.write("FETCH_HEAD", vec![b'x'; size])?;
    let result = fetch_head(&sandbox.path().join("FETCH_HEAD"));
    if should_fail {
        assert_eq!(
            result.expect_err("oversized FETCH_HEAD must fail").kind(),
            io::ErrorKind::InvalidData,
            "FETCH_HEAD must reject {size} bytes"
        );
    } else {
        assert!(
            result?.is_none(),
            "non-remote FETCH_HEAD of {size} bytes must be ignored"
        );
    }
    Ok(())
}

#[rstest]
#[case::safe(MAX_GIT_BYTES - 1, false)]
#[case::at_cap(MAX_GIT_BYTES, false)]
#[case::overflow(MAX_GIT_BYTES + 1, true)]
#[tokio::test]
async fn git_stream_enforces_the_byte_cap(#[case] size: usize, #[case] should_fail: bool) {
    let bytes = vec![b'x'; size];
    let result = read_stream(bytes.as_slice()).await;
    if should_fail {
        assert_eq!(
            result.expect_err("oversized Git stream must fail").kind(),
            io::ErrorKind::InvalidData,
            "Git stream must reject {size} bytes"
        );
    } else {
        assert_eq!(
            result.expect("bounded Git stream should be readable"),
            bytes,
            "Git stream must retain all {size} bytes"
        );
    }
}

#[test]
fn reflog_syntax_is_not_a_valid_segment() {
    assert!(
        !valid_fetch_segment("safe@{1"),
        "a fetch ref segment must reject reflog syntax"
    );
}
