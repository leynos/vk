//! Repository discovery regressions for fetched refs and remote authorities.

use super::*;

#[test]
fn fetched_pull_ref_takes_precedence_over_distinct_origin() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/origin-owner/origin-repo.git"))
        .and_then(|repo| {
            repo.with_fetch_head(
                "deadbeef\t\t'refs/pull/123/head' of https://github.com/upstream/repo.git",
            )
        })
        .expect("build checkout with a pull ref and distinct origin");

    let repository = resolve_repository(DefaultRepo::from(None), Some(fixture.path()))
        .expect("fetched pull ref should select upstream");
    assert_eq!(repository.owner, "upstream", "FETCH_HEAD owner must win");
    assert_eq!(repository.name, "repo", "FETCH_HEAD name must win");
}

#[test]
fn username_https_origin_is_discovered() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://username@github.com/owner/repo.git"))
        .expect("build checkout with a username-bearing origin");

    let repository = repo_from_origin_impl(Some(fixture.path()))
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
fn local_fetch_path_falls_back_to_distinct_github_origin(#[case] local: &camino::Utf8Path) {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("https://github.com/origin-owner/origin-repo.git"))
        .and_then(|repo| {
            repo.with_fetch_head(&format!(
                "deadbeef\tnot-for-merge\tbranch 'main' of {local}"
            ))
        })
        .expect("build checkout with local fetch and GitHub origin");

    let repository = resolve_repository(DefaultRepo::from(None), Some(fixture.path()))
        .expect("local fetch path must give way to GitHub origin");
    assert_eq!(
        repository.owner, "origin-owner",
        "origin owns the repository"
    );
    assert_eq!(repository.name, "origin-repo", "origin supplies the name");
}

#[test]
fn local_origin_path_is_not_a_github_repository() {
    let fixture = GitRepoFixture::on_branch("main")
        .and_then(|repo| repo.with_origin("upstream/repo.git"))
        .expect("build checkout with local origin path");
    assert!(
        repo_from_origin_impl(Some(fixture.path())).is_none(),
        "a local origin path must not be interpreted as a GitHub repository"
    );
}
