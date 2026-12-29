//! Tests for mapping resolve command arguments into resolve options.

use super::super::resolve_options;
use crate::cli_args::GlobalArgs;
use std::path::{Path, PathBuf};

fn global_with_transcript(path: &str) -> GlobalArgs {
    GlobalArgs {
        transcript: Some(PathBuf::from(path)),
        ..GlobalArgs::default()
    }
}

#[test]
fn forwards_transcript_path() {
    let global = global_with_transcript("graphql.jsonl");
    let options = resolve_options(
        &global,
        #[cfg(feature = "unstable-rest-resolve")]
        Some(String::from("reply")),
    );
    assert_eq!(
        options.transcript,
        Some(Path::new("graphql.jsonl")),
        "resolve must receive the configured transcript path"
    );
}

#[test]
fn preserves_absent_transcript() {
    let global = GlobalArgs::default();
    let options = resolve_options(
        &global,
        #[cfg(feature = "unstable-rest-resolve")]
        None,
    );
    assert!(options.transcript.is_none(), "transcript should stay unset");
}

#[cfg(feature = "unstable-rest-resolve")]
#[rstest::rstest]
#[case::defaults(None, None, 10, 5)]
#[case::overrides(Some(7), Some(3), 7, 3)]
fn applies_rest_timeouts(
    #[case] http_timeout: Option<u64>,
    #[case] connect_timeout: Option<u64>,
    #[case] expected_timeout: u64,
    #[case] expected_connect_timeout: u64,
) {
    let global = GlobalArgs {
        http_timeout,
        connect_timeout,
        ..GlobalArgs::default()
    };
    let options = resolve_options(&global, Some(String::from("reply")));
    assert_eq!(
        options.timeout,
        std::time::Duration::from_secs(expected_timeout),
        "unexpected REST reply timeout"
    );
    assert_eq!(
        options.connect_timeout,
        std::time::Duration::from_secs(expected_connect_timeout),
        "unexpected REST connect timeout"
    );
    assert_eq!(
        options.message.as_deref(),
        Some("reply"),
        "reply message must be forwarded"
    );
}
