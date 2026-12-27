//! Tests for `ref_parser` module.

use super::*;
use crate::test_utils::GitRepoFixture;
use rstest::{fixture, rstest};

#[path = "tests/segment_properties.rs"]
mod segment_properties;

/// rstest fixture for a repository on a feature branch.
#[fixture]
fn feature_branch_repo() -> GitRepoFixture {
    GitRepoFixture::on_branch("feature-branch").expect("init feature-branch fixture")
}

/// rstest fixture for a repository with detached HEAD.
#[fixture]
fn detached_head_repo() -> GitRepoFixture {
    GitRepoFixture::detached().expect("init detached HEAD fixture")
}

#[test]
fn parse_url() {
    let (repo, number) =
        parse_pr_reference("https://github.com/owner/repo/pull/42", None).expect("valid reference");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "repo");
    assert_eq!(number, 42);
}

#[test]
fn parse_url_git_suffix() {
    let (repo, number) = parse_pr_reference("https://github.com/owner/repo.git/pull/7", None)
        .expect("valid reference");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "repo");
    assert_eq!(number, 7);
}

#[test]
fn parse_url_dotted_repo_name() {
    let (repo, number) = parse_pr_reference("https://github.com/owner/my.repo.git/pull/5", None)
        .expect("valid reference");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "my.repo");
    assert_eq!(number, 5);
}

#[test]
fn parse_url_plural_segment() {
    let (repo, number) = parse_pr_reference("https://github.com/owner/repo/pulls/13", None)
        .expect("valid reference");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "repo");
    assert_eq!(number, 13);
}

#[tokio::test]
async fn repo_from_fetch_head_git_suffix() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|f| {
            f.with_fetch_head(
                "deadbeef\tnot-for-merge\tbranch 'main' of https://github.com/foo/bar.git",
            )
        })
        .expect("build FETCH_HEAD fixture");

    let repo = git::repo_from_fetch_head(Some(fixture.path()))
        .await
        .expect("Git query")
        .expect("repo from fetch head");
    assert_eq!(repo.owner, "foo");
    assert_eq!(repo.name, "bar");
}

#[tokio::test]
async fn non_regular_fetch_head_is_an_error_before_origin_fallback() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/origin-owner/origin-repo.git"))
        .expect("build checkout with a distinct GitHub origin");
    crate::fs_access::open_owned_dir(fixture.path())
        .expect("open checkout")
        .create_dir(".git/FETCH_HEAD")
        .expect("create non-regular FETCH_HEAD");

    let error = discover_repository(Some(fixture.path()))
        .await
        .expect_err("non-regular FETCH_HEAD must not fall back to origin");
    assert!(
        matches!(error, VkError::GitDiscovery { .. }),
        "FETCH_HEAD read error must propagate: {error:?}"
    );
}

#[tokio::test]
async fn absent_directory_uses_the_callers_working_directory() {
    const CHILD_MARKER: &str = "VK_TEST_DISCOVERY_CWD_CHILD";
    if std::env::var_os(CHILD_MARKER).is_some() {
        let repository = discover_repository(None)
            .await
            .expect("discover origin from child working directory");
        assert_eq!(repository.owner, "cwd-owner", "child cwd selects owner");
        assert_eq!(repository.name, "cwd-repo", "child cwd selects repository");
        return;
    }

    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/cwd-owner/cwd-repo.git"))
        .expect("build checkout with a cwd origin");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .arg("--exact")
        .arg("ref_parser::tests::absent_directory_uses_the_callers_working_directory")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env(CHILD_MARKER, "1")
        .env("GIT_DIR", fixture.path().join("nonexistent-override"))
        .current_dir(fixture.path())
        .output()
        .expect("run discovery test in isolated child cwd");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "child discovery must use fixture cwd: {output:?}"
    );
}

#[path = "tests/discovery_regressions.rs"]
mod discovery_regressions;

#[test]
fn parse_repo_str_git_suffix() {
    let short = parse_repo_str("a/b.git").expect("parse short name");
    assert_eq!(short.owner, "a", "preserve the owner");
    assert_eq!(short.name, "b", "remove the Git suffix");
    for remote in [
        "https://github.com/a/b.git",
        "git@github.com:a/b.git",
        "ssh://git@github.com/a/b.git",
    ] {
        assert_eq!(
            parse_repo_str(remote).map(|repo| (repo.owner, repo.name)),
            Some((short.owner.clone(), short.name.clone())),
            "remote differs from short form: {remote}"
        );
    }
}

#[test]
fn parse_repo_str_rejects_unsafe_segments() {
    for input in [
        "owner/repo?x",
        "owner?x/repo",
        "owner/repo#fragment",
        "owner/..",
        "owner/repo%3Fx",
    ] {
        assert!(
            parse_repo_str(input).is_none(),
            "unsafe repository text must not be parsed: {input:?}"
        );
    }
}

#[test]
fn parse_issue_url() {
    let (repo, number) =
        parse_issue_reference("https://github.com/owner/repo/issues/3", None).expect("valid ref");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "repo");
    assert_eq!(number, 3);
}

#[test]
fn parse_issue_url_plural() {
    let (repo, number) =
        parse_issue_reference("https://github.com/owner/repo/issues/31", None).expect("valid ref");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "repo");
    assert_eq!(number, 31);
}

#[test]
fn parse_issue_url_git_suffix() {
    let (repo, number) = parse_issue_reference("https://github.com/owner/repo.git/issues/9", None)
        .expect("valid ref");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "repo");
    assert_eq!(number, 9);
}

#[test]
fn parse_issue_url_singular() {
    let (repo, number) =
        parse_issue_reference("https://github.com/owner/repo/issue/11", None).expect("valid ref");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "repo");
    assert_eq!(number, 11);
}

#[test]
fn parse_pr_number_with_repo() {
    let (repo, number) = parse_pr_reference("5", Some("foo/bar")).expect("valid ref");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "foo");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "bar");
    assert_eq!(number, 5);
}

#[test]
fn parse_issue_number_with_repo() {
    let (repo, number) = parse_issue_reference("8", Some("baz/qux")).expect("valid ref");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "baz");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "qux");
    assert_eq!(number, 8);
}

#[test]
fn parse_pr_thread_reference_with_comment() {
    let (repo, number, comment) =
        parse_pr_thread_reference("https://github.com/owner/repo/pull/1#discussion_r99", None)
            .expect("parse");
    assert_eq!(repo.as_ref().expect("explicit repository").owner, "owner");
    assert_eq!(repo.as_ref().expect("explicit repository").name, "repo");
    assert_eq!(number, 1);
    assert_eq!(comment, Some(99));
}

#[rstest]
#[case("https://github.com/o/r/pull/1#discussion_r")]
#[case("https://github.com/o/r/pull/1#discussion_rabc")]
fn parse_pr_thread_reference_rejects_bad_fragment(#[case] input: &str) {
    let err = parse_pr_thread_reference(input, None).expect_err("invalid ref");
    assert!(matches!(err, VkError::InvalidRef));
}

#[rstest]
#[tokio::test]
async fn current_branch_parses_symbolic_ref(feature_branch_repo: GitRepoFixture) {
    let branch = current_branch(Some(feature_branch_repo.path()))
        .await
        .expect("Git query")
        .expect("branch from HEAD");
    assert_eq!(branch, "feature-branch");
}

#[rstest]
#[tokio::test]
async fn current_branch_returns_none_for_detached_head(detached_head_repo: GitRepoFixture) {
    assert!(
        current_branch(Some(detached_head_repo.path()))
            .await
            .expect("Git query")
            .is_none(),
        "detached HEAD has no branch"
    );
}

#[rstest]
#[case("#discussion_r123", true)]
#[case("#discussion_r1", true)]
#[case("42#discussion_r123", false)]
#[case("https://github.com/o/r/pull/1#discussion_r123", false)]
#[case("", false)]
#[case("#discussion_", false)]
fn is_fragment_only_detects_bare_fragments(#[case] input: &str, #[case] expected: bool) {
    assert_eq!(is_fragment_only(input), expected);
}

#[test]
fn parse_fragment_only_extracts_comment_id() {
    assert_eq!(parse_fragment_only("#discussion_r123").expect("parse"), 123);
    assert_eq!(parse_fragment_only("#discussion_r1").expect("parse"), 1);
}

#[rstest]
#[case("#discussion_r")]
#[case("#discussion_rabc")]
#[case("42#discussion_r123")]
#[case("")]
fn parse_fragment_only_rejects_invalid_input(#[case] input: &str) {
    assert!(parse_fragment_only(input).is_err());
}

#[tokio::test]
async fn repo_from_origin_extracts_owner_and_name() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|f| f.with_origin("https://github.com/fork-owner/my-repo.git"))
        .expect("build origin fixture");

    let repo = repo_from_origin(Some(fixture.path()))
        .await
        .expect("Git query")
        .expect("repo from origin");
    assert_eq!(repo.owner, "fork-owner");
    assert_eq!(repo.name, "my-repo");
}

#[tokio::test]
async fn repo_from_origin_returns_none_without_remote() {
    let fixture = GitRepoFixture::on_branch("main").expect("init main fixture");

    assert!(
        repo_from_origin(Some(fixture.path()))
            .await
            .expect("Git query")
            .is_none(),
        "missing origin has no repository"
    );
}

#[rstest]
#[case::issue(ResourceType::Issues)]
#[case::pull_request(ResourceType::PullRequest)]
fn bare_number_parses_without_repository_or_git(#[case] resource: ResourceType) {
    let (repo, number) = parse_reference("17", DefaultRepo::from(None), resource)
        .expect("bare number is syntactically valid");
    assert!(
        repo.is_none(),
        "parser must leave repository discovery to its caller"
    );
    assert_eq!(number, 17, "parser must retain the number");
}

#[rstest]
#[case::issue(ResourceType::Issues)]
#[case::pull_request(ResourceType::PullRequest)]
fn invalid_explicit_repository_does_not_discover(#[case] resource: ResourceType) {
    let error = parse_reference("3", DefaultRepo::from(Some("owner/repo?x")), resource)
        .expect_err("invalid explicit repository must fail during parsing");
    assert!(
        matches!(error, VkError::InvalidRef),
        "invalid default is a parser error: {error:?}"
    );
}

#[tokio::test]
async fn repository_discovery_prefers_fetch_head_over_origin() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/fork/repo.git"))
        .and_then(|repo| {
            repo.with_fetch_head(
                "deadbeef\t\tbranch 'main' of https://github.com/upstream/repo.git",
            )
        })
        .expect("build fork fixture");
    let repo = resolve_repository(None, || discover_repository(Some(fixture.path())))
        .await
        .expect("discover repository");
    assert_eq!(repo.owner, "upstream", "fetched upstream takes precedence");
}

#[tokio::test]
async fn repository_discovery_falls_back_to_origin() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/fork/repo.git"))
        .expect("build origin fixture");
    let repo = resolve_repository(None, || discover_repository(Some(fixture.path())))
        .await
        .expect("discover repository");
    assert_eq!(
        repo.owner, "fork",
        "origin supplies repository without fetch"
    );
}

#[tokio::test]
async fn discovery_failure_only_applies_to_an_absent_repository() {
    let explicit = parse_repo_str("example/project").expect("valid repository");
    let unavailable = async || Err(VkError::RepoNotFound);
    let repo = resolve_repository(Some(explicit), unavailable)
        .await
        .expect("explicit repository bypasses Git");
    assert_eq!(repo.owner, "example", "the parsed owner must survive");
    assert!(
        matches!(
            resolve_repository(None, unavailable).await,
            Err(VkError::RepoNotFound)
        ),
        "the command must receive the lookup failure"
    );
}
