//! Tests for pagination helpers.
//!
//! The traversal behaviours (item concatenation, error discarding, cursor
//! advancement) are covered by the `paginate_operation` tests in
//! `crate::api::client::pagination`; this module covers the [`PageInfo`]
//! cursor invariants those traversals rely on.

use super::{CursorHistory, MAX_PAGES, traverse_pages};
use crate::api::{GraphQlError, PageInfo, PaginationError};
use futures::executor::block_on;
use metrics::{Key, Label, with_local_recorder};
use metrics_util::{
    CompositeKey, MetricKind,
    debugging::{DebugValue, DebuggingRecorder},
};
use proptest::prelude::*;
use proptest::test_runner::Config;
use rstest::rstest;
use std::cell::Cell;
use std::collections::HashSet;
use std::ops::ControlFlow;

#[test]
fn page_cap_emits_the_operational_metric() {
    let recorder = DebuggingRecorder::new();
    let snapshotter = recorder.snapshotter();
    let fetches = Cell::new(0usize);
    let result = with_local_recorder(&recorder, || {
        block_on(traverse_pages(
            None,
            |_| {
                let page = fetches.get();
                fetches.set(page + 1);
                async move {
                    Ok::<_, GraphQlError>((
                        (),
                        PageInfo {
                            has_next_page: true,
                            end_cursor: Some(format!("cursor-{page}")),
                        },
                    ))
                }
            },
            |()| ControlFlow::<(), ()>::Continue(()),
        ))
    });
    assert!(
        matches!(
            result,
            Err(GraphQlError::Pagination(PaginationError::PageLimit { .. }))
        ),
        "an endless connection must reach the page limit"
    );
    assert_eq!(
        fetches.get(),
        MAX_PAGES,
        "the limit must stop the next fetch"
    );

    let expected = CompositeKey::new(
        MetricKind::Counter,
        Key::from_parts(
            "vk.api.graphql.pagination.page_limit.total",
            Vec::<Label>::new(),
        ),
    );
    let snapshot = snapshotter.snapshot().into_vec();
    assert!(
        snapshot
            .iter()
            .any(|(key, _, _, value)| { *key == expected && *value == DebugValue::Counter(1) }),
        "the page limit must emit one observable counter increment: {snapshot:?}"
    );
}

#[rstest]
#[case(false, None, None)]
#[case(false, Some(String::from("extra")), None)]
#[case(true, Some(String::from("abc")), Some("abc"))]
fn next_cursor_ok_cases(
    #[case] has_next_page: bool,
    #[case] end_cursor: Option<String>,
    #[case] expected: Option<&str>,
) {
    let info = PageInfo {
        has_next_page,
        end_cursor,
    };
    let next = info.next_cursor().expect("cursor");
    assert_eq!(next, expected);
}

proptest! {
    #![proptest_config(Config::with_cases(32))]

    #[test]
    fn traversal_stops_before_reusing_a_cursor(
        seed in "[a-z]{1,8}",
        unique_pages in 0usize..12,
    ) {
        let fetches = Cell::new(0usize);
        let repeated = seed.clone();
        let result = block_on(traverse_pages(
            Some(seed.clone()),
            |cursor| {
                let page = fetches.get();
                fetches.set(page + 1);
                let expected_cursor = if page == 0 { Some(seed.clone()) } else {
                    Some(format!("{seed}-{}", page - 1))
                };
                assert_eq!(cursor, expected_cursor, "fetch must use the preceding cursor");
                let next = if page == unique_pages { repeated.clone() } else {
                    format!("{seed}-{page}")
                };
                async move { Ok::<_, GraphQlError>((page, PageInfo {
                    has_next_page: true,
                    end_cursor: Some(next),
                })) }
            },
            |_| ControlFlow::<usize, ()>::Continue(()),
        ));
        prop_assert!(matches!(&result, Err(GraphQlError::Pagination(PaginationError::RepeatedCursor))),
            "repeated cursor must fail: {result:?}");
        prop_assert_eq!(fetches.get(), unique_pages + 1,
            "a repeated cursor must not cause another fetch");
    }

    #[test]
    fn traversal_stops_when_a_next_page_has_no_cursor(prefix_pages in 0usize..12) {
        let fetches = Cell::new(0usize);
        let result = block_on(traverse_pages(
            None,
            |_| {
                let page = fetches.get();
                fetches.set(page + 1);
                let next = (page < prefix_pages).then(|| format!("cursor-{page}"));
                async move { Ok::<_, GraphQlError>((page, PageInfo {
                    has_next_page: true,
                    end_cursor: next,
                })) }
            },
            |_| ControlFlow::<usize, ()>::Continue(()),
        ));
        prop_assert!(matches!(&result, Err(GraphQlError::Pagination(PaginationError::MissingCursor { .. }))),
            "missing cursor must fail: {result:?}");
        prop_assert_eq!(fetches.get(), prefix_pages + 1,
            "missing cursor must stop before another fetch");
    }

    #[test]
    fn traversal_enforces_the_page_cap(seed in "[a-z]{1,8}") {
        let fetches = Cell::new(0usize);
        let result = block_on(traverse_pages(
            None,
            |_| {
                let page = fetches.get();
                fetches.set(page + 1);
                let next = format!("{seed}-{page}");
                async move { Ok::<_, GraphQlError>((page, PageInfo {
                    has_next_page: true,
                    end_cursor: Some(next),
                })) }
            },
            |_| ControlFlow::<usize, ()>::Continue(()),
        ));
        prop_assert!(matches!(&result, Err(GraphQlError::Pagination(PaginationError::PageLimit { max_pages: MAX_PAGES }))),
            "page cap must produce the shared pagination error: {result:?}");
        prop_assert_eq!(fetches.get(), MAX_PAGES,
            "the cap must prevent request {} + 1", MAX_PAGES);
    }

    #[test]
    fn early_exit_avoids_cursor_validation_and_another_fetch(stop_at in 0usize..12) {
        let fetches = Cell::new(0usize);
        let result = block_on(traverse_pages(
            None,
            |_| {
                let page = fetches.get();
                fetches.set(page + 1);
                let next = (page != stop_at).then(|| format!("cursor-{page}"));
                async move { Ok::<_, GraphQlError>((page, PageInfo {
                    has_next_page: true,
                    end_cursor: next,
                })) }
            },
            |page| if page == stop_at {
                ControlFlow::Break(page)
            } else {
                ControlFlow::Continue(())
            },
        ));
        prop_assert!(matches!(&result, Ok(Some(found)) if *found == stop_at),
            "early exit must return the found page: {result:?}");
        prop_assert_eq!(fetches.get(), stop_at + 1,
            "early exit must avoid later requests");
    }
}

#[test]
fn next_cursor_errors_without_cursor() {
    let info = PageInfo {
        has_next_page: true,
        end_cursor: None,
    };
    let err = info.next_cursor().expect_err("missing cursor");
    assert!(matches!(
        err,
        GraphQlError::Pagination(PaginationError::MissingCursor { .. })
    ));
}

proptest! {
    #[test]
    fn page_info_terminates_or_replaces_the_cursor(
        has_next_page in any::<bool>(),
        end_cursor in proptest::option::of("[a-z0-9]{1,16}"),
    ) {
        let page = PageInfo {
            has_next_page,
            end_cursor: end_cursor.clone(),
        };
        let cursor = page.next_cursor();

        if has_next_page {
            if let Some(expected) = end_cursor {
                prop_assert_eq!(cursor.expect("cursor"), Some(expected.as_str()));
            } else {
                prop_assert!(matches!(cursor, Err(GraphQlError::Pagination(PaginationError::MissingCursor { .. }))), "missing cursor must fail");
            }
        } else {
            prop_assert_eq!(cursor.expect("terminal page"), None);
        }
    }

    #[test]
    fn cursor_history_stops_before_a_repeated_cursor_is_reused(
        initial in proptest::option::of("[a-z0-9]{1,16}"),
        pages in proptest::collection::vec(
            (any::<bool>(), proptest::option::of("[a-z0-9]{1,16}")),
            0..32,
        ),
    ) {
        let mut history = CursorHistory::new(initial.as_deref());
        let mut expected_seen: HashSet<String> = initial.into_iter().collect();

        for (has_next_page, end_cursor) in pages {
            let page = PageInfo {
                has_next_page,
                end_cursor: end_cursor.clone(),
            };
            match page.next_cursor() {
                Ok(None) => break,
                Err(error) => {
                    prop_assert!(matches!(error, GraphQlError::Pagination(PaginationError::MissingCursor { .. })), "missing cursor must fail");
                    break;
                }
                Ok(Some(cursor)) => {
                    let is_new = expected_seen.insert(cursor.to_string());
                    let result = history.record_next(cursor);
                    prop_assert_eq!(result.is_ok(), is_new);
                    if !is_new {
                        prop_assert!(matches!(result, Err(GraphQlError::Pagination(PaginationError::RepeatedCursor))));
                        break;
                    }
                }
            }
        }
    }
}
