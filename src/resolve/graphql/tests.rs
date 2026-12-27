//! Plain-value tests for review-comment thread lookup.

use super::*;
use crate::ref_parser::RepoInfo;
use mockall::Sequence;
use rstest::rstest;

/// Build a candidate thread from comment database IDs.
fn thread(id: &str, comment_ids: Vec<u64>) -> ThreadCandidate {
    ThreadCandidate {
        id: id.to_owned(),
        comment_ids: comment_ids.into_iter().map(|id| id.to_string()).collect(),
        comments_truncated: false,
        comments_incomplete: false,
    }
}

/// Build one domain page with a given thread cursor.
fn page(comment_ids: Vec<u64>, end_cursor: Option<&str>, has_next: bool) -> ThreadLookupPage {
    ThreadLookupPage {
        threads: comment_ids
            .into_iter()
            .map(|id| Some(thread(&format!("thread-{id}"), vec![id])))
            .collect(),
        page_info: PageInfo {
            end_cursor: end_cursor.map(ToOwned::to_owned),
            has_next_page: has_next,
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LookupFailure {
    MissingCursor,
    RepeatedCursor,
    Missing(MissingResource),
    Truncated(u64),
    Incomplete(u64),
}

fn lookup_failure(error: VkError) -> LookupFailure {
    use crate::api::PaginationError;
    match error {
        VkError::Pagination(PaginationError::MissingCursor { .. }) => LookupFailure::MissingCursor,
        VkError::Pagination(PaginationError::RepeatedCursor) => LookupFailure::RepeatedCursor,
        VkError::ResourceNotFound(resource) => LookupFailure::Missing(resource),
        VkError::TruncatedDiscussion { comment_id } => LookupFailure::Truncated(comment_id),
        VkError::IncompleteDiscussion { comment_id } => LookupFailure::Incomplete(comment_id),
        other => panic!("unexpected lookup error {other:?}"),
    }
}

fn reference(repo: &RepoInfo) -> CommentRef<'_> {
    CommentRef {
        repo,
        pull_number: 1,
        comment_id: 42,
    }
}

#[rstest]
#[case::incomplete(true, true, LookupFailure::Incomplete(42))]
#[case::truncated(true, false, LookupFailure::Truncated(42))]
#[case::not_found(false, false, LookupFailure::Missing(MissingResource::Comment(42)))]
fn thread_lookup_error_reports_the_terminal_lookup_result(
    #[case] comments_truncated: bool,
    #[case] incomplete: bool,
    #[case] expected: LookupFailure,
) {
    assert_eq!(
        lookup_failure(thread_lookup_error(42, comments_truncated, incomplete)),
        expected,
        "wrong terminal outcome"
    );
}

#[rstest]
#[case::missing_cursor(vec![page(vec![], None, true)], LookupFailure::MissingCursor)]
#[case::repeated_cursor(
    vec![page(vec![], Some("a"), true), page(vec![], Some("a"), true)],
    LookupFailure::RepeatedCursor,
)]
#[case::cursor_cycle(
    vec![
        page(vec![], Some("a"), true),
        page(vec![], Some("b"), true),
        page(vec![], Some("a"), true),
    ],
    LookupFailure::RepeatedCursor,
)]
#[case::not_found(
    vec![page(vec![1], Some("a"), true), page(vec![2], None, false)],
    LookupFailure::Missing(MissingResource::Comment(42)),
)]
#[tokio::test]
async fn pagination_errors(#[case] pages: Vec<ThreadLookupPage>, #[case] expected: LookupFailure) {
    let mut mock = MockReviewCommentsFetcher::new();
    let mut sequence = Sequence::new();
    for page in pages {
        mock.expect_fetch_review_comments()
            .times(1)
            .in_sequence(&mut sequence)
            .returning(move |_| Ok(page.clone()));
    }
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let error = get_thread_id(&mock, reference(&repo))
        .await
        .expect_err("expected traversal error");
    assert_eq!(lookup_failure(error), expected, "wrong pagination failure");
}

#[tokio::test]
async fn fetcher_errors_propagate_without_becoming_absence() {
    let mut mock = MockReviewCommentsFetcher::new();
    mock.expect_fetch_review_comments()
        .times(1)
        .returning(|_| Err(MissingResource::Repository.into()));
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let error = get_thread_id(&mock, reference(&repo))
        .await
        .expect_err("repository error must propagate");
    assert_eq!(
        lookup_failure(error),
        LookupFailure::Missing(MissingResource::Repository),
        "fetcher failure must not become a missing comment"
    );
}

#[tokio::test]
async fn finds_thread_owning_the_comment() {
    let mut mock = MockReviewCommentsFetcher::new();
    let mut sequence = Sequence::new();
    for page in [page(vec![1], Some("a"), true), page(vec![42], None, false)] {
        mock.expect_fetch_review_comments()
            .times(1)
            .in_sequence(&mut sequence)
            .returning(move |_| Ok(page.clone()));
    }
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let id = get_thread_id(&mock, reference(&repo))
        .await
        .expect("thread id");
    assert_eq!(id, "thread-42", "find comment on the later thread page");
}

#[test]
fn finds_comment_in_a_later_thread_on_the_same_page() {
    let threads = vec![
        Some(thread("thread-1", vec![1])),
        Some(thread("thread-42", vec![42])),
    ];
    let search = find_thread_in_page(threads, "42");
    assert_eq!(
        search.thread_id.as_deref(),
        Some("thread-42"),
        "find the second thread"
    );
    assert!(
        !search.comments_truncated,
        "complete comments must not be truncated"
    );
}

#[tokio::test]
async fn reports_truncated_thread_comments_before_comment_not_found() {
    let mut lookup_page = page(vec![1], None, false);
    lookup_page
        .threads
        .first_mut()
        .and_then(Option::as_mut)
        .expect("thread exists")
        .comments_truncated = true;
    let mut mock = MockReviewCommentsFetcher::new();
    mock.expect_fetch_review_comments()
        .times(1)
        .returning(move |_| Ok(lookup_page.clone()));
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let error = get_thread_id(&mock, reference(&repo))
        .await
        .expect_err("truncated comments must be reported");
    assert!(
        matches!(error, VkError::TruncatedDiscussion { comment_id: 42 }),
        "partial lookup must identify the requested comment: {error:?}"
    );
}

#[rstest]
#[case::null_thread(true)]
#[case::null_comment(false)]
#[tokio::test]
async fn null_candidates_prevent_a_confirmed_miss(#[case] null_thread: bool) {
    let mut response = page(vec![], None, false);
    response.threads = if null_thread {
        vec![None]
    } else {
        let mut candidate = thread("thread", vec![]);
        candidate.comments_incomplete = true;
        vec![Some(candidate)]
    };
    let mut mock = MockReviewCommentsFetcher::new();
    mock.expect_fetch_review_comments()
        .times(1)
        .returning(move |_| Ok(response.clone()));
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let error = get_thread_id(&mock, reference(&repo))
        .await
        .expect_err("null candidate prevents a confirmed miss");
    assert_eq!(
        lookup_failure(error),
        LookupFailure::Incomplete(42),
        "null candidate is incomplete evidence"
    );
}

#[test]
fn a_positive_hit_overrides_preceding_null_evidence() {
    let search = find_thread_in_page(vec![None, Some(thread("owner", vec![42]))], "42");
    assert_eq!(
        search.thread_id.as_deref(),
        Some("owner"),
        "retain the known owner"
    );
}

#[rstest]
#[case::repository(serde_json::json!({}), "repository")]
#[case::pull_request(serde_json::json!({"repository": {}}), "pullRequest")]
#[tokio::test]
async fn omitted_thread_resource_is_malformed(
    #[case] data: serde_json::Value,
    #[case] field: &str,
) {
    use crate::test_utils::{TestClient, start_server};

    let TestClient { client, join, .. } =
        start_server(vec![serde_json::json!({"data": data}).to_string()]);
    let repo = RepoInfo {
        owner: "owner".into(),
        name: "repo".into(),
    };
    let error = get_thread_id(
        &client,
        CommentRef {
            repo: &repo,
            pull_number: 42,
            comment_id: 1,
        },
    )
    .await
    .expect_err("omitted field must fail");
    join.shutdown().await;
    assert!(
        matches!(&error, VkError::BadResponseSerde { message, .. } if message.contains(field)),
        "omitted {field} must fail decoding: {error:?}"
    );
}
