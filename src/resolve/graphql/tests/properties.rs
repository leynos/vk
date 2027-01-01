//! Property-test review-thread pagination in `get_thread_id`.
//!
//! Generate runs of one to seven pages, any of which may lack its nodes, with
//! the requested comment on one page or on none. A lookup that stopped early
//! would report an existing comment as missing, and `vk resolve` would then
//! refuse to act on it. The parent `graphql/tests.rs` module supplies the page
//! builders, and its `MockReviewCommentsFetcher` checks each cursor and the
//! number of requests.

use super::*;
use proptest::prelude::*;

/// A traversal: for each page, whether its nodes are absent, and the page that
/// holds the requested comment, if any.
fn traversal() -> impl Strategy<Value = (Vec<bool>, Option<usize>)> {
    proptest::collection::vec(any::<bool>(), 1..8).prop_flat_map(|absent| {
        let pages = absent.len();
        (Just(absent), proptest::option::of(0..pages))
    })
}

/// Build page `index` of a traversal; the matching page always has its node.
fn traversal_page(absent: &[bool], matching: Option<usize>, index: usize) -> ThreadPage {
    let has_next = index + 1 < absent.len();
    let next = format!("cursor-{index}");
    let cursor = has_next.then_some(next.as_str());
    if matching == Some(index) {
        page(vec![42], cursor, has_next)
    } else if absent.get(index).copied().unwrap_or_default() {
        absent_nodes_page(cursor, has_next)
    } else {
        page(vec![1], cursor, has_next)
    }
}

proptest! {
    #[test]
    fn lookup_follows_the_cursor_to_the_comment_or_the_last_page(
        (absent, matching) in traversal(),
    ) {
        let expected_requests = matching.map_or(absent.len(), |index| index + 1);
        let mut mock = MockReviewCommentsFetcher::new();
        let mut sequence = Sequence::new();
        for index in 0..expected_requests {
            let response = traversal_page(&absent, matching, index);
            let after = index.checked_sub(1).map(|previous| format!("cursor-{previous}"));
            mock.expect_fetch_review_comments()
                .times(1)
                .in_sequence(&mut sequence)
                .withf(move |query| query.after == after)
                .returning(move |_| Ok(response.clone()));
        }
        let repo = RepoInfo {
            owner: "o".into(),
            name: "r".into(),
        };
        let reference = CommentRef {
            repo: &repo,
            pull_number: 1,
            comment_id: 42,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let result = runtime.block_on(get_thread_id(&mock, reference));
        match matching {
            Some(_) => prop_assert!(
                matches!(&result, Ok(id) if id == "thread-42"),
                "expected thread-42 to be found, got {result:?}"
            ),
            None => prop_assert!(
                matches!(result, Err(VkError::CommentNotFound { comment_id: 42 })),
                "expected CommentNotFound for comment 42, got {result:?}"
            ),
        }
        mock.checkpoint();
    }
}
