//! Unit tests for GraphQL review-thread resolution.

use super::*;
use crate::ref_parser::RepoInfo;
use mockall::Sequence;
use rstest::rstest;
use thread_for_comment_query::{
    ThreadForCommentQueryRepositoryPullRequest,
    ThreadForCommentQueryRepositoryPullRequestReviewThreads,
    ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodes,
    ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodesComments,
    ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodesCommentsNodes,
    ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodesCommentsPageInfo,
    ThreadForCommentQueryRepositoryPullRequestReviewThreadsPageInfo,
};

/// Build one thread node containing the given comment database ids.
fn thread(
    id: &str,
    comment_ids: Vec<u64>,
) -> ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodes {
    ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodes {
        id: id.into(),
        comments: ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodesComments {
            nodes: Some(
                comment_ids
                    .into_iter()
                    .map(|database_id| {
                        Some(ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodesCommentsNodes {
                            full_database_id: Some(database_id.to_string()),
                        })
                    })
                    .collect(),
            ),
            page_info:
                ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodesCommentsPageInfo {
                    end_cursor: None,
                    has_next_page: false,
                },
        },
    }
}

/// Build a page of review threads, each holding one comment id, with the
/// given pagination cursor.
fn page(comment_ids: Vec<u64>, end_cursor: Option<&str>, has_next: bool) -> ThreadPage {
    ThreadPage {
        repository: Some(ThreadRepository {
            pull_request: Some(ThreadForCommentQueryRepositoryPullRequest {
                review_threads: ThreadForCommentQueryRepositoryPullRequestReviewThreads {
                    page_info: ThreadForCommentQueryRepositoryPullRequestReviewThreadsPageInfo {
                        end_cursor: end_cursor.map(ToOwned::to_owned),
                        has_next_page: has_next,
                    },
                    nodes: Some(
                        comment_ids
                            .into_iter()
                            .map(|id| Some(thread(&format!("thread-{id}"), vec![id])))
                            .collect(),
                    ),
                },
            }),
        }),
    }
}

#[test]
fn next_thread_cursor_finishes_without_a_next_page() {
    let page_info = ThreadForCommentQueryRepositoryPullRequestReviewThreadsPageInfo {
        end_cursor: Some("unused".to_string()),
        has_next_page: false,
    };

    assert!(matches!(
        next_thread_cursor(&page_info, &mut CursorHistory::new(Some("previous")),),
        Ok(None)
    ));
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

#[rstest]
#[case::missing_end_cursor(
    ThreadForCommentQueryRepositoryPullRequestReviewThreadsPageInfo {
        end_cursor: None,
        has_next_page: true,
    },
    Some("previous".to_string()),
    LookupFailure::MissingCursor
)]
#[case::repeated_cursor(
    ThreadForCommentQueryRepositoryPullRequestReviewThreadsPageInfo {
        end_cursor: Some("previous".to_string()),
        has_next_page: true,
    },
    Some("previous".to_string()),
    LookupFailure::RepeatedCursor
)]
fn next_thread_cursor_rejects_invalid_progress(
    #[case] page_info: ThreadForCommentQueryRepositoryPullRequestReviewThreadsPageInfo,
    #[case] previous: Option<String>,
    #[case] expected: LookupFailure,
) {
    let error = next_thread_cursor(&page_info, &mut CursorHistory::new(previous.as_deref()))
        .expect_err("invalid pagination must fail");
    assert_eq!(lookup_failure(error), expected, "wrong cursor failure");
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
#[case::missing_repository(
    vec![ThreadPage { repository: None }],
    LookupFailure::Missing(MissingResource::Repository),
)]
#[case::missing_pull_request(
    vec![ThreadPage { repository: Some(ThreadRepository { pull_request: None }) }],
    LookupFailure::Missing(MissingResource::PullRequest(1)),
)]
#[case::missing_cursor(vec![page(vec![], None, true)], LookupFailure::MissingCursor)]
#[case::repeated_cursor(
    vec![
        page(vec![], Some("a"), true),
        page(vec![], Some("a"), true),
    ],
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
    vec![
        page(vec![1], Some("a"), true),
        page(vec![2], None, false),
    ],
    LookupFailure::Missing(MissingResource::Comment(42)),
)]
#[tokio::test]
async fn pagination_errors(#[case] pages: Vec<ThreadPage>, #[case] expected: LookupFailure) {
    let mut mock = MockReviewCommentsFetcher::new();
    let mut seq = Sequence::new();
    for page in pages {
        let p = page.clone();
        mock.expect_fetch_review_comments()
            .times(1)
            .in_sequence(&mut seq)
            .returning(move |_| Ok(p.clone()));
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
    let err = get_thread_id(&mock, reference)
        .await
        .expect_err("expected error");
    assert_eq!(lookup_failure(err), expected, "wrong pagination failure");
}

#[tokio::test]
async fn finds_thread_owning_the_comment() {
    let mut mock = MockReviewCommentsFetcher::new();
    let mut seq = Sequence::new();
    let pages = vec![
        page(vec![1], Some("a"), true),
        // Second page: the thread for comment 42 holds the requested comment.
        page(vec![42], None, false),
    ];
    for page in pages {
        let p = page.clone();
        mock.expect_fetch_review_comments()
            .times(1)
            .in_sequence(&mut seq)
            .returning(move |_| Ok(p.clone()));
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
    let id = get_thread_id(&mock, reference).await.expect("thread id");
    assert_eq!(id, "thread-42");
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
        "find target"
    );
    assert!(!search.comments_truncated, "no thread was capped");
    assert!(!search.incomplete, "all preceding nodes were present");
}

/// A nullable node cannot establish that an absent comment is truly missing.
#[rstest]
#[case::null_thread(None)]
#[case::null_comment(Some(thread("thread", vec![])))]
#[case::null_comment_id(Some(thread("thread", vec![1])))]
fn null_nodes_make_the_page_incomplete(
    #[case] mut node: Option<ThreadForCommentQueryRepositoryPullRequestReviewThreadsNodes>,
) {
    if let Some(thread) = node.as_mut() {
        if thread.comments.nodes.as_ref().is_some_and(Vec::is_empty) {
            thread.comments.nodes = Some(vec![None]);
        } else {
            thread
                .comments
                .nodes
                .as_mut()
                .expect("comment list")
                .first_mut()
                .and_then(Option::as_mut)
                .expect("comment")
                .full_database_id = None;
        }
    }
    let search = find_thread_in_page(vec![node], "42");
    assert!(search.incomplete, "a null node prevents a confirmed miss");
    assert!(search.thread_id.is_none(), "the target was not found");
}

#[rstest]
#[case::null_thread_list(true)]
#[case::null_comment_list(false)]
#[tokio::test]
async fn null_lists_are_incomplete_searches(#[case] null_threads: bool) {
    let mut response = page(vec![1], None, false);
    let threads = &mut response
        .repository
        .as_mut()
        .expect("repository")
        .pull_request
        .as_mut()
        .expect("pull request")
        .review_threads;
    if null_threads {
        threads.nodes = None;
    } else {
        threads
            .nodes
            .as_mut()
            .expect("thread list")
            .first_mut()
            .and_then(Option::as_mut)
            .expect("thread")
            .comments
            .nodes = None;
    }
    let mut mock = MockReviewCommentsFetcher::new();
    mock.expect_fetch_review_comments()
        .times(1)
        .returning(move |_| Ok(response.clone()));
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let error = get_thread_id(
        &mock,
        CommentRef {
            repo: &repo,
            pull_number: 1,
            comment_id: 42,
        },
    )
    .await
    .expect_err("incomplete search must fail");
    assert_eq!(
        lookup_failure(error),
        LookupFailure::Incomplete(42),
        "do not report absence"
    );
}

#[tokio::test]
async fn reports_truncated_thread_comments_before_comment_not_found() {
    let mut page = page(vec![1], None, false);
    let thread = page
        .repository
        .as_mut()
        .and_then(|repository| repository.pull_request.as_mut())
        .and_then(|pull_request| pull_request.review_threads.nodes.as_mut())
        .and_then(|nodes| nodes.first_mut())
        .and_then(Option::as_mut)
        .expect("thread node");
    thread.comments.page_info.has_next_page = true;
    let mut mock = MockReviewCommentsFetcher::new();
    mock.expect_fetch_review_comments()
        .times(1)
        .returning(move |_| Ok(page.clone()));
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };

    let error = get_thread_id(
        &mock,
        CommentRef {
            repo: &repo,
            pull_number: 1,
            comment_id: 42,
        },
    )
    .await
    .expect_err("truncated comments must be reported");

    assert!(
        matches!(error, VkError::TruncatedDiscussion { comment_id: 42 }),
        "partial lookup must identify the requested comment"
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
    let reference = CommentRef {
        repo: &repo,
        pull_number: 42,
        comment_id: 1,
    };
    let error = get_thread_id(&client, reference)
        .await
        .expect_err("omitted field must fail");
    join.shutdown().await;
    assert!(
        matches!(&error, VkError::BadResponseSerde { message, .. } if message.contains(field)),
        "omitted {field} must fail decoding: {error:?}"
    );
}
