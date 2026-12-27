//! Envelope decoding and wire-to-domain mapping tests.

use super::*;
use crate::ref_parser::RepoInfo;
use serde_json::json;

/// Build one wire node with an optional head-owner login.
fn node(number: u64, head_owner: Option<&str>) -> PrNode {
    PrNode {
        number,
        head_repository: head_owner.map(|login| HeadRepository {
            owner: Owner {
                login: login.to_string(),
            },
        }),
    }
}

/// Build a response envelope around the given nodes.
fn envelope(nodes: Vec<PrNode>, has_next_page: bool, end_cursor: Option<&str>) -> PrForBranchData {
    PrForBranchData {
        repository: Some(PrForBranchRepository {
            pull_requests: PrConnection {
                nodes,
                page_info: PageInfo {
                    has_next_page,
                    end_cursor: end_cursor.map(ToOwned::to_owned),
                },
            },
        }),
    }
}

#[test]
fn deserialize_pr_for_branch_response() {
    let json = json!({
        "repository": {
            "pullRequests": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [{
                    "number": 42,
                    "headRepository": {
                        "owner": { "login": "fork-owner" }
                    }
                }]
            }
        }
    });
    let data: PrForBranchData = serde_json::from_value(json).expect("deserialize");
    let repository = data.repository.expect("repository");
    let pr = repository
        .pull_requests
        .nodes
        .first()
        .expect("at least one node");
    assert_eq!(pr.number, 42, "retain PR metadata");
    assert_eq!(
        pr.head_repository
            .as_ref()
            .expect("head repository")
            .owner
            .login,
        "fork-owner",
        "retain PR metadata"
    );
}

#[test]
fn deserialize_pr_for_branch_empty() {
    let json = json!({
        "repository": {
            "pullRequests": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": []
            }
        }
    });
    let data: PrForBranchData = serde_json::from_value(json).expect("deserialize");
    assert!(
        data.repository
            .expect("repository")
            .pull_requests
            .nodes
            .is_empty(),
        "no branch matches"
    );
}

#[test]
fn deserialize_pr_for_branch_null_head_repository() {
    // headRepository can be null for PRs from deleted forks
    let json = json!({
        "repository": {
            "pullRequests": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [{
                    "number": 99,
                    "headRepository": null
                }]
            }
        }
    });
    let data: PrForBranchData = serde_json::from_value(json).expect("deserialize");
    let repository = data.repository.expect("repository");
    let pr = repository
        .pull_requests
        .nodes
        .first()
        .expect("at least one node");
    assert_eq!(pr.number, 99, "retain PR without fork");
    assert!(pr.head_repository.is_none(), "retain PR without fork");
}

#[test]
fn maps_nodes_and_page_info_into_a_domain_page() {
    let data = envelope(
        vec![node(7, Some("fork-owner")), node(9, None)],
        true,
        Some("page-2"),
    );

    let page = data.into_page().expect("repository maps to a page");

    assert_eq!(
        page.prs,
        vec![
            CandidatePr {
                number: 7,
                head_owner: Some("fork-owner".to_string()),
            },
            CandidatePr {
                number: 9,
                head_owner: None,
            },
        ],
        "preserve page metadata"
    );
    assert!(page.page_info.has_next_page, "preserve page metadata");
    assert_eq!(
        page.page_info.end_cursor.as_deref(),
        Some("page-2"),
        "preserve page metadata"
    );
}

#[test]
fn null_repository_is_a_typed_missing_resource() {
    let data: PrForBranchData = serde_json::from_value(json!({ "repository": null }))
        .expect("nullable repository must deserialize");
    let error = data.into_page().expect_err("missing repository must fail");
    assert_eq!(
        error,
        MissingResource::Repository,
        "branch lookup must report a semantic absence"
    );
}

#[test]
fn into_candidate_drops_the_head_repository_envelope() {
    assert_eq!(
        node(11, Some("fork-owner")).into_candidate(),
        CandidatePr {
            number: 11,
            head_owner: Some("fork-owner".to_string()),
        },
        "into candidate drops the head repository envelope"
    );
    assert_eq!(
        node(12, None).into_candidate(),
        CandidatePr {
            number: 12,
            head_owner: None,
        },
        "into candidate drops the head repository envelope"
    );
}

#[tokio::test]
async fn fetch_pr_page_sends_the_request_variables() {
    let body = json!({"data": {"repository": {"pullRequests": {
        "nodes": [{"number": 42, "headRepository": {"owner": {"login": "fork-owner"}}}],
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}})
    .to_string();
    let crate::test_utils::TestClient {
        client,
        join,
        requests,
        ..
    } = crate::test_utils::start_server(vec![body]);
    let repo = RepoInfo {
        owner: "owner".into(),
        name: "repository".into(),
    };

    let page = client
        .fetch_pr_page(PrPageRequest {
            owner: &repo.owner,
            name: &repo.name,
            branch: "feature",
            after: None,
        })
        .await
        .expect("fetch page");

    assert_eq!(page.prs.len(), 1, "check branch query");
    {
        let requests = requests.lock().expect("lock requests");
        let request = requests.first().expect("one request");
        assert_eq!(
            request.get("operationName"),
            Some(&json!("PrForBranchQuery")),
            "check branch query"
        );
        assert_eq!(
            request.pointer("/variables/owner"),
            Some(&json!("owner")),
            "check branch query"
        );
        assert_eq!(
            request.pointer("/variables/name"),
            Some(&json!("repository")),
            "check branch query"
        );
        assert_eq!(
            request.pointer("/variables/headRef"),
            Some(&json!("feature")),
            "check branch query"
        );
        assert_eq!(
            request.pointer("/variables/after"),
            Some(&serde_json::Value::Null),
            "check branch query"
        );
    }
    join.shutdown().await;
}
