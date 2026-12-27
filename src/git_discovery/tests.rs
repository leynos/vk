//! Exercise repository discovery in isolated Git worktrees without changing cwd.

use super::*;
use crate::test_utils::GitRepoFixture;
use rstest::rstest;

#[rstest]
#[case::upstream(
    Some("deadbeef\t\tbranch 'main' of https://github.com/upstream/repo.git\n"),
    "upstream/repo"
)]
#[case::userless(
    Some("deadbeef\t\tbranch 'main' of github.com:upstream/repo.git\n"),
    "upstream/repo"
)]
#[case::misleading_branch(
    Some(
        "deadbeef\t\tbranch 'github.com/acme/tool/topic' of https://github.com/upstream/repo.git\n"
    ),
    "upstream/repo"
)]
#[case::foreign(
    Some(
        "deadbeef\t\tbranch 'github.com/acme/tool/topic' of https://example.org/upstream/repo.git\n"
    ),
    "fork/repo"
)]
#[case::missing(None, "fork/repo")]
#[case::empty(Some(""), "fork/repo")]
#[tokio::test]
async fn fetch_head_precedes_origin(
    #[case] fetched: Option<&str>,
    #[case] expected: &str,
) -> io::Result<()> {
    let fixture = GitRepoFixture::on_branch("main")?.with_origin("git@github.com:fork/repo.git")?;
    let fixture = match fetched {
        Some(content) => fixture.with_fetch_head(content)?,
        None => fixture,
    };
    let actual = repository_in(fixture.path()).await?;
    assert_eq!(
        actual.as_deref(),
        Some(expected),
        "wrong default repository"
    );
    Ok(())
}

#[rstest]
#[case("github.com:upstream/repo.git", Some("upstream/repo"))]
#[case("other@github.com:upstream/repo.git", Some("upstream/repo"))]
#[case("git@othergithub.com:upstream/repo.git", None)]
#[case("https://example.org/github.com/acme/tool", None)]
#[tokio::test]
async fn origin_without_fetch_head(
    #[case] remote: &str,
    #[case] expected: Option<&str>,
) -> io::Result<()> {
    let fixture = GitRepoFixture::on_branch("main")?.with_origin(remote)?;
    assert_eq!(
        repository_in(fixture.path()).await?.as_deref(),
        expected,
        "wrong origin for {remote}"
    );
    Ok(())
}

#[tokio::test]
async fn missing_repository_and_missing_origin_are_absences() -> io::Result<()> {
    let outside = tempfile::tempdir()?;
    let bare_origin = GitRepoFixture::on_branch("main")?;
    for path in [outside.path(), bare_origin.path()] {
        assert_eq!(
            repository_in(path).await?,
            None,
            "missing Git metadata must leave the default unset"
        );
    }
    Ok(())
}

#[tokio::test]
async fn oversized_fetch_head_cannot_redirect_a_reply_to_the_fork() -> io::Result<()> {
    let content = "x".repeat(MAX_FETCH_BYTES + 1);
    let fixture = GitRepoFixture::on_branch("main")?
        .with_origin("git@github.com:fork/repo.git")?
        .with_fetch_head(&content)?;
    let error = repository_in(fixture.path())
        .await
        .expect_err("truncated FETCH_HEAD is unsafe");
    assert_eq!(
        error.kind(),
        io::ErrorKind::InvalidData,
        "expected a bounded-read failure"
    );
    Ok(())
}

#[tokio::test]
async fn broken_git_configuration_is_not_absence() -> io::Result<()> {
    let fixture = GitRepoFixture::on_branch("main")?;
    let mut config = fs_access::create_file(&fixture.path().join(".git/config"))?;
    std::io::Write::write_all(&mut config, b"[broken section\n")?;
    drop(config);
    assert!(
        repository_in(fixture.path()).await.is_err(),
        "Git configuration failure must propagate"
    );
    Ok(())
}

#[tokio::test]
async fn git_output_cannot_be_silently_truncated() {
    let bytes = vec![b'x'; MAX_GIT_BYTES + 1];
    let error = read_stream(bytes.as_slice())
        .await
        .expect_err("oversized output");
    assert_eq!(
        error.kind(),
        io::ErrorKind::InvalidData,
        "oversized Git stream must fail"
    );
}

#[tokio::test]
async fn non_regular_fetch_head_prevents_origin_fallback() -> io::Result<()> {
    let fixture = GitRepoFixture::on_branch("main")?.with_origin("git@github.com:fork/repo.git")?;
    fs_access::open_owned_dir(&fixture.path().join(".git/FETCH_HEAD"))?;
    assert!(
        repository_in(fixture.path()).await.is_err(),
        "a non-regular FETCH_HEAD must fail before selecting the fork"
    );
    Ok(())
}

#[rstest]
#[case::legacy(128, "fatal: No such remote 'origin'\n", true)]
#[case::current(2, "error: No such remote 'origin'\n", true)]
#[case::other_remote(128, "fatal: No such remote 'other'\n", false)]
#[case::permission(128, "fatal: permission denied\n", false)]
#[case::wrong_status(1, "fatal: No such remote 'origin'\n", false)]
fn origin_absence(#[case] code: i32, #[case] stderr: &str, #[case] absent: bool) {
    assert_eq!(
        Query::Origin.absent(Some(code), stderr.as_bytes()),
        absent,
        "unexpected absence classification for {code} and {stderr:?}"
    );
}
