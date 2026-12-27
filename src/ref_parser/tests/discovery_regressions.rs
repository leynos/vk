//! Repository discovery regressions for fetched refs and remote authorities.

use super::*;

#[rstest]
#[case::pull("'refs/pull/123/head'")]
#[case::apostrophe("branch 'bob's-fix'")]
#[case::uppercase_extension("branch 'release.LOCK'")]
#[case::period_in_directory("branch 'series./one'")]
#[case::plus("branch 'feature+fix'")]
#[case::unicode("branch 'révision'")]
#[tokio::test]
async fn fetched_named_ref_takes_precedence_over_distinct_origin(#[case] named_ref: &str) {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/origin-owner/origin-repo.git"))
        .and_then(|repo| {
            repo.with_fetch_head(&format!(
                "deadbeef\t\t{named_ref} of https://github.com/upstream/repo.git"
            ))
        })
        .expect("build checkout with a fetched ref and distinct origin");

    let repository = resolve_repository(None, || discover_repository(Some(fixture.path())))
        .await
        .expect("fetched ref should select upstream");
    assert_eq!(repository.owner, "upstream", "FETCH_HEAD owner must win");
    assert_eq!(repository.name, "repo", "FETCH_HEAD name must win");
}

#[rstest]
#[case::unnamed("'local'/target' of github.com:wrong/repo")]
#[case::pull_lookalike("'refs/pull/123/head' of local' of github.com:wrong/repo")]
#[case::branch_lookalike("branch 'main' of 'local'/target' of github.com:wrong/repo")]
#[case::tag_lookalike("tag 'v1' of 'local'/target' of github.com:wrong/repo")]
#[case::lock_suffix("branch 'release.lock' of github.com:wrong/repo")]
#[case::hidden_segment("branch 'topic/.hidden' of github.com:wrong/repo")]
#[case::reflog("branch 'topic@{1}' of github.com:wrong/repo")]
#[case::malformed_ref("'refs/pull/../head' of github.com:wrong/repo")]
#[tokio::test]
async fn ambiguous_local_fetch_falls_back_to_origin(#[case] description: &str) {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/origin-owner/origin-repo.git"))
        .and_then(|repo| repo.with_fetch_head(&format!("deadbeef\t\t{description}")))
        .expect("build checkout with ambiguous local fetch");

    let repository = resolve_repository(None, || discover_repository(Some(fixture.path())))
        .await
        .expect("ambiguous fetch must give way to origin");
    assert_eq!(
        repository.owner, "origin-owner",
        "origin must win ambiguity"
    );
    assert_eq!(repository.name, "origin-repo", "origin must win ambiguity");
}

#[tokio::test]
async fn username_https_origin_is_discovered() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://username@github.com/owner/repo.git"))
        .expect("build checkout with a username-bearing origin");

    let repository = repo_from_origin(Some(fixture.path()))
        .await
        .expect("read configured origin")
        .expect("GitHub username must not hide the origin repository");
    assert_eq!(repository.owner, "owner", "origin owner must be retained");
    assert_eq!(repository.name, "repo", "origin name must be retained");
}

#[test]
fn username_https_explicit_default_is_parsed() {
    let repository = parse_repo_str("https://username@github.com/owner/repo.git")
        .expect("GitHub username must not hide the explicit repository");
    assert_eq!(repository.owner, "owner", "default owner must be retained");
    assert_eq!(repository.name, "repo", "default name must be retained");
}

#[rstest]
#[case::relative(camino::Utf8Path::new("upstream/repo.git"))]
#[case::spaces(camino::Utf8Path::new("./vendor github.com:owner/repo.git"))]
#[case::separator(camino::Utf8Path::new("./vendor of github.com:owner/repo.git"))]
#[tokio::test]
async fn local_fetch_path_falls_back_to_distinct_github_origin(#[case] local: &camino::Utf8Path) {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/origin-owner/origin-repo.git"))
        .and_then(|repo| {
            repo.with_fetch_head(&format!(
                "deadbeef\tnot-for-merge\tbranch 'main' of {local}"
            ))
        })
        .expect("build checkout with local fetch and GitHub origin");

    let repository = resolve_repository(None, || discover_repository(Some(fixture.path())))
        .await
        .expect("local fetch path must give way to GitHub origin");
    assert_eq!(
        repository.owner, "origin-owner",
        "origin owns the repository"
    );
    assert_eq!(repository.name, "origin-repo", "origin supplies the name");
}

#[tokio::test]
async fn local_origin_path_is_not_a_github_repository() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("upstream/repo.git"))
        .expect("build checkout with local origin path");
    assert!(
        repo_from_origin(Some(fixture.path()))
            .await
            .expect("read local origin")
            .is_none(),
        "a local origin path must not be interpreted as a GitHub repository"
    );
}
