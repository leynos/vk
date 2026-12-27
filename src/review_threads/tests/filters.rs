//! Selection predicates for plain review thread values.

use super::*;
use rstest::rstest;

#[test]
fn selection_by_file_retains_matches() {
    let threads = vec![
        ReviewThread {
            comments: vec![ReviewComment {
                path: "src/lib.rs".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        ReviewThread {
            comments: vec![ReviewComment {
                path: "README.md".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
    ];
    let files = vec![String::from("README.md")];
    let options = FetchOptions {
        files,
        ..FetchOptions::default()
    };
    let filtered: Vec<_> = threads
        .into_iter()
        .filter(|thread| should_load_thread(thread, false, &options))
        .collect();
    assert_eq!(filtered.len(), 1, "only the matching file should remain");
    let path = filtered
        .first()
        .and_then(|t| t.comments.first())
        .map(|c| c.path.as_str());
    assert_eq!(path, Some("README.md"), "retain the requested file path");
}

#[rstest]
#[case::mixed(
    vec![
        ReviewThread { is_outdated: true, ..Default::default() },
        ReviewThread { is_outdated: false, ..Default::default() },
    ],
    1,
)]
#[case::empty(vec![], 0)]
#[case::all_outdated(
    vec![
        ReviewThread { is_outdated: true, ..Default::default() },
        ReviewThread { is_outdated: true, ..Default::default() },
    ],
    0,
)]
#[case::none_outdated(
    vec![
        ReviewThread { is_outdated: false, ..Default::default() },
        ReviewThread { is_outdated: false, ..Default::default() },
    ],
    2,
)]
fn selection_by_outdated_state(#[case] threads: Vec<ReviewThread>, #[case] expected_len: usize) {
    let options = FetchOptions::default();
    let filtered: Vec<_> = threads
        .into_iter()
        .filter(|thread| should_load_thread(thread, false, &options))
        .collect();
    assert_eq!(
        filtered.len(),
        expected_len,
        "wrong count of current threads"
    );
    assert!(
        filtered.iter().all(|thread| !thread.is_outdated),
        "outdated threads must be excluded"
    );
}
