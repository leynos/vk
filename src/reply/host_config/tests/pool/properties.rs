//! Property tests for token-pool shape, selection, duplicates and suffix rules.
//!
//! The finite `rstest` tables pin each named diagnostic. These properties cover
//! the open-ended input space: pool sizes up to the limit, unique and repeated
//! locations or names, exact selector matching and relative suffix
//! normalization.

use std::path::PathBuf;

use proptest::prelude::*;
use proptest::sample::Index;

use crate::reply::host_config::HostError;
use crate::reply::host_config::pool::{self, Paths, Request, Source};

/// A valid lowercase credential filename.
fn name() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9]{0,7}"
}

/// Between one and the maximum number of distinct credential names.
fn unique_names() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(name(), 1..=pool::MAX_ENTRIES).prop_map(|names| {
        let unique: std::collections::BTreeSet<_> = names.into_iter().collect();
        unique.into_iter().collect()
    })
}

/// Platform-absolute home directory for path resolution.
fn home() -> PathBuf {
    std::env::temp_dir().join("vk-properties-home")
}

/// Platform-absolute systemd credentials directory for path resolution.
fn credentials() -> PathBuf {
    std::env::temp_dir().join("vk-properties-credentials")
}

/// Resolve a pool using temporary directories that are absolute on every host.
fn resolve_with(files: &[String], selector: Option<&str>) -> Result<Source, HostError> {
    let home = home();
    let credentials = credentials();
    pool::resolve(
        Request {
            file: None,
            files: Some(files),
            selector,
        },
        Paths {
            home: Some(&home),
            credentials_directory: Some(&credentials),
        },
    )
}

/// Platform-absolute paths for path expectations.
fn paths() -> (PathBuf, PathBuf) {
    (home(), credentials())
}

/// Render distinct home-relative pool paths for `names`.
fn home_files(names: &[String]) -> Vec<String> {
    names.iter().map(|name| format!("~/{name}")).collect()
}

proptest! {
    #[test]
    fn accepts_any_unique_pool_within_bounds(names in unique_names()) {
        let files = home_files(&names);
        let first = names.first().map(String::as_str);
        let selector = if files.len() == 1 { None } else { first };
        let selected = resolve_with(&files, selector)
        .map(|source| match source {
            Source::Pool { entries, selected } => Some((entries.len(), selected)),
            Source::Single(_) => None,
        })
        .map_err(|error| error.code);
        prop_assert_eq!(selected, Ok(Some((files.len(), 0))));
    }

    #[test]
    fn rejects_pools_over_the_entry_limit(names in prop::collection::vec(name(), pool::MAX_ENTRIES + 1)) {
        let files = home_files(&names);
        let error = resolve_with(&files, None).err().map(|error| error.code);
        prop_assert_eq!(error, Some("invalid_configuration"));
    }

    #[test]
    fn rejects_repeated_final_names(
        names in unique_names().prop_map(|names| names.into_iter().take(pool::MAX_ENTRIES - 2).collect::<Vec<_>>()),
        index in any::<Index>(),
    ) {
        let mut files = home_files(&names);
        let repeated = names
            .get(index.index(names.len()))
            .cloned()
            .unwrap_or_default();
        files.push(format!("~/first/{repeated}"));
        files.push(format!("~/second/{repeated}"));
        let error = resolve_with(&files, Some(&repeated)).err().map(|error| error.code);
        prop_assert_eq!(error, Some("duplicate_token_name"));
    }

    #[test]
    fn rejects_repeated_paths(
        names in unique_names().prop_map(|names| names.into_iter().take(pool::MAX_ENTRIES - 1).collect::<Vec<_>>()),
        index in any::<Index>(),
    ) {
        let mut files = home_files(&names);
        let repeated = files
            .get(index.index(files.len()))
            .cloned()
            .unwrap_or_default();
        files.push(repeated);
        let selector = names.first().map(String::as_str);
        let error = resolve_with(&files, selector).err().map(|error| error.code);
        prop_assert_eq!(error, Some("duplicate_token_name"));
    }

    #[test]
    fn selects_exactly_matching_names(
        names in unique_names(),
        index in any::<Index>(),
        choice in 0_u8..3,
        fresh in "[A-Z][A-Z0-9]{0,5}",
    ) {
        let files = home_files(&names);
        let existing = names
            .get(index.index(names.len()))
            .cloned()
            .unwrap_or_default();
        let selector = match choice {
            0 => None,
            1 => Some(existing.clone()),
            _ => Some(fresh.clone()),
        };
        let result = resolve_with(&files, selector.as_deref()).map(|source| match source {
            Source::Pool { selected, .. } => Some(selected),
            Source::Single(_) => None,
        });
        let expected = match selector.as_deref() {
            None if files.len() == 1 => Ok(Some(0)),
            None => Err("credential_selection_required"),
            Some(name) => names
                .iter()
                .position(|candidate| candidate == name)
                .map_or(Err("unknown_reply_credential"), |position| Ok(Some(position))),
        };
        prop_assert_eq!(result.map_err(|error| error.code), expected);
    }

    #[test]
    fn normalizes_leading_current_directory_components(
        leading in 0_usize..4,
        tail in prop::collection::vec(name(), 1..4),
    ) {
        let mut parts = vec!["."; leading];
        parts.extend(tail.iter().map(String::as_str));
        let suffix = parts.join("/");
        let file = format!("${{CREDENTIALS_DIRECTORY}}/{suffix}");
        let files = [file];
        let source = resolve_with(&files, None).ok();
        let (_, credentials) = paths();
        let expected = tail.iter().fold(credentials, |path, part| path.join(part));
        let actual = match source {
            Some(Source::Pool { entries, .. }) => entries.first().map(|entry| entry.path.clone()),
            _ => None,
        };
        prop_assert_eq!(actual, Some(expected));
    }

    #[test]
    fn rejects_unsafe_credentials_suffixes(
        tail in prop::collection::vec(name(), 1..4),
        index in any::<Index>(),
        defect in 0_u8..5,
    ) {
        let mut parts: Vec<String> = tail.clone();
        let suffix = match defect {
            0 => {
                let position = index.index(parts.len() + 1);
                parts.insert(position, "..".to_owned());
                parts.join("/")
            }
            1 => {
                let position = index.index(parts.len() + 1);
                parts.insert(position, String::new());
                parts.join("/")
            }
            2 => format!("{}/", tail.join("/")),
            3 => {
                let position = 1 + index.index(parts.len());
                parts.insert(position.min(parts.len()), ".".to_owned());
                parts.join("/")
            }
            _ => format!("/{}", tail.join("/")),
        };
        let files = [format!("${{CREDENTIALS_DIRECTORY}}/{suffix}")];
        let error = resolve_with(&files, None).err().map(|error| error.code);
        prop_assert_eq!(error, Some("invalid_configuration"));
    }
}
