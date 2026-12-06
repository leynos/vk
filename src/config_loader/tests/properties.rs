//! Property tests for configuration-argument extraction.
//!
//! The generated cases cover arbitrary orderings of ordinary tokens,
//! selectors, and the `--` terminator. The finite `rstest` cases pin the
//! individual spellings; these properties pin the ordering contract.

use super::global_discovery_args_from_iter;
use proptest::prelude::*;
use std::ffi::OsString;

/// One logical argument in a generated command line.
#[derive(Clone, Debug)]
enum Arg {
    /// A token that is not a selector.
    Ordinary(String),
    /// The `--` terminator.
    Terminator,
    /// `--config-path PATH`.
    Separate(String),
    /// `--config-path=PATH`.
    Joined(String),
}

/// Generate one logical argument.
fn arg_strategy() -> impl Strategy<Value = Arg> {
    let value = "[a-z][a-z0-9-]{0,7}";
    prop_oneof![
        value.prop_map(Arg::Ordinary),
        Just(Arg::Terminator),
        value.prop_map(Arg::Separate),
        value.prop_map(Arg::Joined),
    ]
}

/// Expand logical arguments into process tokens.
fn to_tokens(args: &[Arg]) -> Vec<OsString> {
    let mut tokens = vec![OsString::from("vk")];
    for arg in args {
        match arg {
            Arg::Ordinary(value) => tokens.push(value.into()),
            Arg::Terminator => tokens.push("--".into()),
            Arg::Separate(value) => {
                tokens.push("--config-path".into());
                tokens.push(value.into());
            }
            Arg::Joined(value) => tokens.push(format!("--config-path={value}").into()),
        }
    }
    tokens
}

/// Model the selector tokens that survive extraction.
fn expected(args: &[Arg]) -> Vec<OsString> {
    let mut filtered = vec![OsString::from("vk")];
    for arg in args {
        match arg {
            Arg::Ordinary(_) => {}
            Arg::Terminator => break,
            Arg::Separate(value) => {
                filtered.push("--config-path".into());
                filtered.push(value.into());
            }
            Arg::Joined(value) => filtered.push(format!("--config-path={value}").into()),
        }
    }
    filtered
}

proptest! {
    #[test]
    fn selector_extraction_preserves_order_and_stops_at_the_terminator(
        args in prop::collection::vec(arg_strategy(), 0..12)
    ) {
        let filtered = global_discovery_args_from_iter(to_tokens(&args));

        prop_assert_eq!(filtered, expected(&args));
    }
}
