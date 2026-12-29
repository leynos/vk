//! Verify that only clap's parsed selector reaches configuration discovery.
//!
//! Exercise `crate::Cli` in `src/main.rs` and `discovery_args` in the parent
//! loader across selector spellings and positions. Keep literal arguments after
//! `--` and file filters outside discovery. Complement the sibling module's
//! finite `rstest` cases with generated selector values.

use clap::Parser;
use proptest::prelude::*;
use std::ffi::OsString;

proptest! {
    #[test]
    fn only_the_parsed_selector_reaches_discovery(
        path in "[a-z][a-z0-9-]{0,7}\\.toml",
        before_command in any::<bool>(),
        joined in any::<bool>(),
        filters in prop::collection::vec("[a-z]{1,10}", 0..8),
    ) {
        let mut args = vec!["vk".to_owned()];
        if !before_command { args.push("pr".to_owned()); }
        if joined {
            args.push(format!("--config-path={path}"));
        } else {
            args.extend(["--config-path".to_owned(), path.clone()]);
        }
        if before_command { args.push("pr".to_owned()); }
        args.extend(["1".to_owned(), "--".to_owned(), "--config-path=ignored".to_owned()]);
        args.extend(filters);
        let cli = crate::Cli::try_parse_from(args).expect("valid PR command");
        prop_assert_eq!(
            super::super::discovery_args(cli.config_path.as_deref()),
            vec![OsString::from("vk"), OsString::from(format!("--config-path={path}"))]
        );
    }
}
