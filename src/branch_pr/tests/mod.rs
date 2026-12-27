//! Tests for `branch_pr` module.
//!
//! Wire-envelope decoding is covered by the submodule tests in [`super::wire`];
//! these tests exercise owner matching and early exit in `find_pr_number`
//! using mock page requests. The shared API traversal advances the cursor.

use super::*;
use mockall::Sequence;
use rstest::rstest;

/// Build a candidate with an optional head owner.
fn candidate(number: u64, head_owner: Option<&str>) -> CandidatePr {
    CandidatePr {
        number,
        head_owner: head_owner.map(ToOwned::to_owned),
    }
}

/// Build a page around the given candidates.
fn page(prs: Vec<CandidatePr>, has_next_page: bool, end_cursor: Option<&str>) -> PrPage {
    PrPage {
        prs,
        page_info: PageInfo {
            has_next_page,
            end_cursor: end_cursor.map(ToOwned::to_owned),
        },
    }
}

#[test]
fn filter_prs_by_head_owner() {
    let prs = [
        candidate(1, Some("other-owner")),
        candidate(2, Some("target-owner")),
        candidate(3, None), // Deleted fork
    ];

    assert_eq!(
        select_candidate(&prs, Some("target-owner")),
        Some(2),
        "select the matching fork's PR",
    );
    assert_eq!(
        select_candidate(&prs, Some("TARGET-OWNER")),
        Some(2),
        "compare owner names without ASCII case",
    );
    assert_eq!(
        select_candidate(&prs, Some("unknown")),
        None,
        "reject candidates from other owners",
    );
    assert_eq!(
        select_candidate(&prs, None),
        Some(1),
        "without an owner filter select GitHub's first candidate",
    );
}

#[rstest]
#[case::matching(Some("fork-owner"), "fork-owner", true)]
#[case::case_insensitive(Some("Fork-Owner"), "fork-owner", true)]
#[case::different_owner(Some("other-owner"), "fork-owner", false)]
#[case::deleted_fork(None, "fork-owner", false)]
fn head_owner_matches_reports_candidate_eligibility(
    #[case] head_owner: Option<&str>,
    #[case] filter: &str,
    #[case] expected: bool,
) {
    assert_eq!(
        candidate(1, head_owner).head_owner_matches(filter),
        expected
    );
}

#[tokio::test]
async fn stops_at_the_first_page_without_a_next_cursor() {
    let mut mock = MockPrForBranchFetcher::new();
    mock.expect_fetch_pr_page()
        .times(1)
        .returning(|_| Ok(page(vec![], false, None)));
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };

    let error = find_pr_number(&mock, &repo, "feature", None)
        .await
        .expect_err("no candidate to match");

    assert!(
        matches!(&error, VkError::ResourceNotFound(crate::MissingResource::Branch(branch)) if branch.as_ref() == "feature"),
        "expected ResourceNotFound(MissingResource::Branch(\"feature\")), got {error:?}"
    );
}

#[tokio::test]
async fn requests_the_cursor_returned_by_the_previous_page() {
    let mut mock = MockPrForBranchFetcher::new();
    let mut seq = Sequence::new();
    mock.expect_fetch_pr_page()
        .times(1)
        .in_sequence(&mut seq)
        .withf(|request| request.after.is_none() && request.branch == "feature")
        .returning(|_| {
            Ok(page(
                vec![candidate(1, Some("other-owner"))],
                true,
                Some("page-2"),
            ))
        });
    mock.expect_fetch_pr_page()
        .times(1)
        .in_sequence(&mut seq)
        .withf(|request| request.after.as_deref() == Some("page-2"))
        .returning(|_| Ok(page(vec![candidate(42, Some("target-owner"))], false, None)));
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };

    let number = find_pr_number(&mock, &repo, "feature", Some("target-owner"))
        .await
        .expect("second page match");

    assert_eq!(number, 42, "the second page match must be selected");
}

mod fetch_pr_for_branch_tests;

mod fetcher_tests;
