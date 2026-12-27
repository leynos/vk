//! Tests for review-thread selection filters.

use super::*;

#[test]
fn filter_threads_by_files_retains_matches() {
    let threads = vec![
        ReviewThread {
            comments: CommentConnection {
                nodes: vec![ReviewComment {
                    path: "src/lib.rs".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        },
        ReviewThread {
            comments: CommentConnection {
                nodes: vec![ReviewComment {
                    path: "README.md".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        },
    ];
    let files = vec![String::from("README.md")];
    let filtered = filter_threads_by_files(threads, &files);
    assert_eq!(filtered.len(), 1, "filter threads by files retains matches");
    let path = filtered
        .first()
        .and_then(|t| t.comments.nodes.first())
        .map(|c| c.path.as_str());
    assert_eq!(
        path,
        Some("README.md"),
        "filter threads by files retains matches"
    );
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
fn exclude_outdated_threads_filters(
    #[case] threads: Vec<ReviewThread>,
    #[case] expected_len: usize,
) {
    let filtered = super::exclude_outdated_threads(threads);
    assert_eq!(
        filtered.len(),
        expected_len,
        "exclude outdated threads filters"
    );
    assert!(
        filtered.iter().all(|t| !t.is_outdated),
        "exclude outdated threads filters"
    );
}

#[rstest]
#[case::outdated(
    |threads| super::filter_outdated_threads(threads),
    |thread: &mut ReviewThread, value| thread.is_outdated = value,
    |thread: &ReviewThread| thread.is_outdated,
    "outdated",
)]
#[case::unresolved(
    |threads| filter_unresolved_threads(threads),
    |thread: &mut ReviewThread, value| thread.is_resolved = value,
    |thread: &ReviewThread| thread.is_resolved,
    "resolved",
)]
fn filter_functions_exclude_matching_threads<F, S, G>(
    #[case] filter_fn: F,
    #[case] set_field: S,
    #[case] get_field: G,
    #[case] field_name: &str,
) where
    F: Fn(Vec<ReviewThread>) -> Vec<ReviewThread>,
    S: Fn(&mut ReviewThread, bool),
    G: Fn(&ReviewThread) -> bool,
{
    let mut threads = vec![ReviewThread::default(), ReviewThread::default()];
    let [first, second] = &mut threads[..] else {
        unreachable!()
    };
    set_field(first, true);
    set_field(second, false);

    let filtered = filter_fn(threads);
    assert_eq!(
        filtered.len(),
        1,
        "should retain exactly one thread for {field_name}"
    );
    assert!(
        !get_field(filtered.first().expect("thread present")),
        "remaining thread should have {field_name} = false"
    );
}
