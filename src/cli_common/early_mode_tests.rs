//! Tests for early output-mode detection.
//!
//! The named cases document the grammar corners; the property compares the
//! detector with `clap`'s own parse over generated argument vectors.

use std::ffi::OsString;

use clap::CommandFactory;
use proptest::prelude::*;
use rstest::rstest;

use super::{EarlyMode, detect};
use crate::Cli;

/// A valid watch target.
const URL: &str = "https://github.com/o/r/pull/1";

/// Build an argument vector with the program name prepended.
fn argv(arguments: &[&str]) -> Vec<OsString> {
    std::iter::once("vk")
        .chain(arguments.iter().copied())
        .map(OsString::from)
        .collect()
}

/// What `clap` itself concludes, when the vector parses.
fn clap_mode(arguments: &[OsString]) -> Option<EarlyMode> {
    let matches = Cli::command().try_get_matches_from(arguments).ok()?;
    let command = matches.subcommand();
    Some(EarlyMode {
        is_reply: matches!(command, Some(("reply", _))),
        is_watch: matches!(command, Some(("watch", _))),
        wants_json: command
            .is_some_and(|(name, sub)| matches!(name, "watch" | "reply") && sub.get_flag("json")),
    })
}

#[rstest]
#[case::plain(&["watch", URL], true, false)]
#[case::json_after_target(&["watch", URL, "--json"], true, true)]
#[case::json_before_target(&["watch", "--json", URL], true, true)]
#[case::json_with_broken_target(&["watch", "--json"], true, true)]
#[case::json_with_unknown_flag(&["watch", URL, "--json", "--bogus"], true, true)]
#[case::value_spelling_json(&["watch", URL, "--timeout=--json"], true, false)]
#[case::literal_after_terminator(&["watch", "--", "--json"], true, false)]
#[case::global_value_before(&["--repo", "watch", "watch", URL, "--json"], true, true)]
#[case::global_value_named_watch(&["--repo", "watch", "pr"], false, false)]
#[case::option_missing_its_value(&["watch", URL, "--timeout", "--json"], true, true)]
#[case::global_selector_missing_its_value(&["watch", URL, "--config-path", "--json"], true, true)]
#[case::value_then_flag(&["watch", URL, "--timeout", "5m", "--json"], true, true)]
#[case::other_command(&["pr", "--json"], false, false)]
#[case::short_value(&["resolve", "-m", "watch", "--json"], false, false)]
#[case::inline_flag_value(&["watch", URL, "--json=true"], true, false)]
#[case::no_arguments(&[], false, false)]
fn detects_mode(#[case] arguments: &[&str], #[case] is_watch: bool, #[case] wants_json: bool) {
    let mode = detect(&Cli::command(), &argv(arguments));
    assert_eq!(
        mode,
        EarlyMode {
            is_reply: false,
            is_watch,
            wants_json
        },
        "unexpected early mode for {arguments:?}"
    );
}

#[rstest]
#[case(&["reply", "1#issuecomment-42", "--json"], true)]
#[case(&["reply", "1#issuecomment-42"], false)]
#[case(&["reply", "--no-such-option", "--json"], true)]
fn detects_reply_mode(#[case] arguments: &[&str], #[case] wants_json: bool) {
    assert_eq!(
        detect(&Cli::command(), &argv(arguments)),
        EarlyMode {
            is_reply: true,
            is_watch: false,
            wants_json
        },
        "wrong reply mode for {arguments:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_non_unicode_argument_is_a_positional() {
    use std::os::unix::ffi::OsStringExt;

    let arguments = vec![
        OsString::from("vk"),
        OsString::from("watch"),
        OsString::from_vec(vec![0xff, 0xfe]),
        OsString::from("--json"),
    ];
    let mode = detect(&Cli::command(), &arguments);
    assert!(
        mode.is_watch && mode.wants_json,
        "a non-Unicode positional must not hide a later --json: {mode:?}"
    );
}

/// Fragments from which argument vectors are generated.
///
/// The pool mixes global options, both spellings of value-taking options,
/// values that spell `--json`, the terminator, and other sub-commands, so
/// generated vectors reach every branch of the detector.
fn fragment() -> impl Strategy<Value = Vec<&'static str>> {
    prop_oneof![
        Just(vec!["watch"]),
        Just(vec!["reply"]),
        Just(vec!["--message", "body"]),
        Just(vec![URL]),
        Just(vec!["--json"]),
        Just(vec!["--required"]),
        Just(vec!["--no-input"]),
        Just(vec!["--timeout", "5m"]),
        Just(vec!["--timeout=--json"]),
        Just(vec!["--transport", "poll"]),
        Just(vec!["--limit=10"]),
        Just(vec!["--repo", "o/r"]),
        Just(vec!["--repo=--json"]),
        Just(vec!["--config-path", "cfg.toml"]),
        Just(vec!["--"]),
        Just(vec!["pr"]),
    ]
}

proptest! {
    /// Whenever `clap` accepts a vector, the detector agrees with it about
    /// both the selected command and the `--json` flag.
    #[test]
    fn agrees_with_clap_on_accepted_vectors(
        fragments in proptest::collection::vec(fragment(), 0..7)
    ) {
        let arguments = argv(&fragments.concat());
        if let Some(expected) = clap_mode(&arguments) {
            prop_assert_eq!(detect(&Cli::command(), &arguments), expected);
        }
    }
}

/// The property is conditional on `clap` accepting the vector. These
/// witnesses show the condition is satisfiable for each material class, so a
/// pass is not vacuous.
#[rstest]
#[case::json(&["watch", URL, "--json"])]
#[case::not_json(&["watch", URL, "--timeout=--json"])]
#[case::after_terminator(&["watch", "--json", "--", URL])]
#[case::global_first(&["--repo=--json", "watch", URL])]
#[case::other_command(&["pr"])]
#[case::reply(&["reply", "1#issuecomment-42", "--message", "body", "--json"])]
fn clap_accepts_a_witness_of_each_class(#[case] arguments: &[&str]) {
    let parsed_arguments = argv(arguments);
    let expected = clap_mode(&parsed_arguments).expect("witness must be accepted by clap");
    assert_eq!(
        detect(&Cli::command(), &parsed_arguments),
        expected,
        "detector must agree with clap on the witness {parsed_arguments:?}"
    );
}
