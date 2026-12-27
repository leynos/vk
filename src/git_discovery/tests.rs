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
#[case::permission_status_two(2, "error: permission denied\n", false)]
#[case::other_remote_status_two(2, "error: No such remote 'other'\n", false)]
#[case::permission(128, "fatal: permission denied\n", false)]
#[case::wrong_status(1, "fatal: No such remote 'origin'\n", false)]
fn origin_absence(#[case] code: i32, #[case] stderr: &str, #[case] absent: bool) {
    assert_eq!(
        Query::Origin.absent(Some(code), stderr.as_bytes()),
        absent,
        "unexpected absence classification for {code} and {stderr:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn stalled_read_has_a_separate_deadline() {
    let started = tokio::time::Instant::now();
    let error = bounded_read(std::future::pending::<()>())
        .await
        .expect_err("a stalled file read must time out");
    assert_eq!(error.kind(), io::ErrorKind::TimedOut, "read timeout kind");
    assert_eq!(
        error.to_string(),
        "FETCH_HEAD read timed out",
        "read diagnostic"
    );
    assert_eq!(
        started.elapsed(),
        std::time::Duration::from_secs(5),
        "read deadline"
    );
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn blocked_git_times_out() -> io::Result<()> {
    use cap_std::fs::{Dir, Permissions, PermissionsExt};
    const CHILD: &str = "VK_TEST_BLOCKED_GIT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let started = tokio::time::Instant::now();
        let Err(error) = git(Path::new("."), Query::Branch).await else {
            panic!("blocked Git must not yield a branch");
        };
        assert_eq!(error.kind(), io::ErrorKind::TimedOut, "Git timeout kind");
        assert_eq!(
            error.to_string(),
            "Git discovery timed out",
            "Git timeout diagnostic"
        );
        assert_eq!(
            started.elapsed(),
            std::time::Duration::from_secs(5),
            "Git deadline"
        );
        return Ok(());
    }

    let dir = tempfile::tempdir()?;
    let root = Dir::open_ambient_dir(dir.path(), cap_std::ambient_authority())?;
    root.write("git", b"#!/bin/sh\nexec /bin/sleep 10\n")?;
    root.set_permissions("git", Permissions::from_mode(0o700))?;
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", "git_discovery::tests::blocked_git_times_out"])
        .env_clear()
        .env(CHILD, "1")
        .env("PATH", dir.path())
        .current_dir(dir.path())
        .output()?;
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "the isolated deadline case must run and pass: {output:?}"
    );
    Ok(())
}
