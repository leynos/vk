//! Tests for command helper utilities.

use super::handle_banner;
use super::is_utf8_locale;
use super::locale_is_utf8;
use ortho_config::MapEnv;
use proptest::prelude::*;
use rstest::rstest;
use std::io::{self, Write};

/// Build an environment holding only the locale variables that are set.
fn locale_env(lc_all: Option<&str>, lc_ctype: Option<&str>, lang: Option<&str>) -> MapEnv {
    [("LC_ALL", lc_all), ("LC_CTYPE", lc_ctype), ("LANG", lang)]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)))
        .fold(MapEnv::new(), |env, (key, value)| env.with_var(key, value))
}

#[rstest]
#[case(Some("en_GB.UTF-8"), None, None, true)]
#[case(Some("en_GB.UTF8"), None, None, true)]
#[case(Some("en_GB.utf8"), None, None, true)]
#[case(Some("en_GB.UTF80"), None, None, false)]
#[case(None, Some("en_GB.UTF-8"), None, true)]
#[case(None, Some("C"), None, false)]
#[case(None, None, Some("en_GB.UTF-8"), true)]
#[case(None, None, Some("C"), false)]
#[case(None, None, None, false)]
#[case::lc_all_c_beats_utf8_lc_ctype(Some("C"), Some("en_GB.UTF-8"), None, false)]
#[case::lc_ctype_c_beats_utf8_lang(None, Some("C"), Some("en_GB.UTF-8"), false)]
#[case::empty_lc_all_beats_utf8_lc_ctype(Some(""), Some("en_GB.UTF-8"), None, false)]
#[case::utf8_lc_all_beats_c_lang(Some("en_GB.UTF-8"), None, Some("C"), true)]
fn detect_utf8_locale_cases(
    #[case] lc_all: Option<&str>,
    #[case] lc_ctype: Option<&str>,
    #[case] lang: Option<&str>,
    #[case] expected: bool,
) {
    let env = locale_env(lc_all, lc_ctype, lang);
    assert_eq!(
        locale_is_utf8(&env),
        expected,
        "the first Unicode-convertible locale variable decides: LC_ALL={lc_all:?} LC_CTYPE={lc_ctype:?} \
         LANG={lang:?}"
    );
}

#[test]
fn handle_banner_returns_true_on_broken_pipe() {
    let broken_pipe =
        || -> std::io::Result<()> { Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe)) };
    assert!(handle_banner(broken_pipe, "start"));
}

#[test]
fn handle_banner_logs_and_returns_false_on_other_errors() {
    let other_err = || -> std::io::Result<()> { Err(std::io::Error::other("boom")) };
    assert!(!handle_banner(other_err, "end"));
}

mod resolve_branch_and_repo_tests {

    //! Tests for branch and repository auto-detection.

    use super::super::branch::BranchContext;
    use super::super::resolve_branch_and_repo;
    use crate::VkError;
    use crate::test_utils::GitRepoFixture;
    use rstest::{fixture, rstest};

    /// Wraps a [`GitRepoFixture`] so each test resolves against the fixture's
    /// working tree: `resolve_branch_and_repo` takes the directory to run git
    /// in, so no test changes the process working directory.
    struct ResolverFixture {
        repo: GitRepoFixture,
    }

    impl ResolverFixture {
        fn enter(repo: GitRepoFixture) -> Self {
            Self { repo }
        }

        fn resolve(&self, default_repo: Option<&str>) -> Result<BranchContext, VkError> {
            resolve_branch_and_repo(default_repo, Some(self.repo.path()))
        }
    }

    const FETCH_HEAD_FALLBACK: &str =
        "deadbeef\tnot-for-merge\tbranch 'main' of https://github.com/fallback/repo.git";
    const FETCH_HEAD_UPSTREAM: &str =
        "deadbeef\tnot-for-merge\tbranch 'main' of https://github.com/upstream/repo.git";

    /// Fixture for a repository on feature-branch with `FETCH_HEAD` only.
    #[fixture]
    fn git_repo_on_feature_branch() -> ResolverFixture {
        let repo = GitRepoFixture::on_branch("feature-branch")
            .and_then(|f| f.with_fetch_head(FETCH_HEAD_FALLBACK))
            .expect("build FETCH_HEAD-only fixture");
        ResolverFixture::enter(repo)
    }

    /// Fixture for a repo with origin remote pointing to a fork.
    #[fixture]
    fn git_repo_with_fork_origin() -> ResolverFixture {
        let repo = GitRepoFixture::on_branch("feature-branch")
            .and_then(|f| f.with_fetch_head(FETCH_HEAD_UPSTREAM))
            .and_then(|f| f.with_origin("https://github.com/fork-owner/repo.git"))
            .expect("build fork-origin fixture");
        ResolverFixture::enter(repo)
    }

    /// Fixture for a fresh worktree: branch and origin set, but no
    /// `FETCH_HEAD` yet. Mirrors a `git worktree add` target before any
    /// `git fetch` has run inside it.
    #[fixture]
    fn git_repo_with_origin_only() -> ResolverFixture {
        let repo = GitRepoFixture::on_branch("feature-branch")
            .and_then(|f| f.with_origin("https://github.com/leynos/chutoro.git"))
            .expect("build origin-only fixture");
        ResolverFixture::enter(repo)
    }

    #[rstest]
    fn returns_repo_from_default_repo_when_provided(git_repo_on_feature_branch: ResolverFixture) {
        let result = git_repo_on_feature_branch.resolve(Some("owner/repo"));
        let ctx = result.expect("should resolve successfully");
        assert_eq!(ctx.repo.owner, "owner", "should use provided repo owner");
        assert_eq!(ctx.repo.name, "repo", "should use provided repo name");
        assert_eq!(
            ctx.branch, "feature-branch",
            "should detect branch from git"
        );
        assert!(ctx.head_owner.is_none(), "no origin remote configured");
    }

    #[rstest]
    fn falls_back_to_fetch_head_when_no_default_repo(git_repo_on_feature_branch: ResolverFixture) {
        let result = git_repo_on_feature_branch.resolve(None);
        let ctx = result.expect("should resolve successfully");
        assert_eq!(
            ctx.repo.owner, "fallback",
            "should use FETCH_HEAD repo owner"
        );
        assert_eq!(ctx.repo.name, "repo", "should use FETCH_HEAD repo name");
        assert_eq!(
            ctx.branch, "feature-branch",
            "should detect branch from git"
        );
    }

    #[rstest]
    fn extracts_head_owner_from_origin_remote(git_repo_with_fork_origin: ResolverFixture) {
        let result = git_repo_with_fork_origin.resolve(Some("upstream/repo"));
        let ctx = result.expect("should resolve successfully");
        assert_eq!(ctx.repo.owner, "upstream", "target repo from --repo flag");
        assert_eq!(ctx.repo.name, "repo", "target repo name");
        assert_eq!(ctx.branch, "feature-branch", "branch from git");
        assert_eq!(
            ctx.head_owner.as_deref(),
            Some("fork-owner"),
            "head owner from origin remote"
        );
    }

    #[rstest]
    fn prefers_fetch_head_over_origin_when_both_present(
        git_repo_with_fork_origin: ResolverFixture,
    ) {
        // FETCH_HEAD identifies the upstream in a fork workflow, so it must
        // win over the user's `origin` remote.
        let ctx = git_repo_with_fork_origin
            .resolve(None)
            .expect("should resolve successfully");
        assert_eq!(ctx.repo.owner, "upstream", "FETCH_HEAD takes precedence");
        assert_eq!(ctx.repo.name, "repo");
        assert_eq!(
            ctx.head_owner.as_deref(),
            Some("fork-owner"),
            "head owner still comes from origin"
        );
    }

    #[rstest]
    fn falls_back_to_origin_when_fetch_head_missing(git_repo_with_origin_only: ResolverFixture) {
        let ctx = git_repo_with_origin_only
            .resolve(None)
            .expect("origin must be used when FETCH_HEAD is absent");
        assert_eq!(ctx.repo.owner, "leynos", "origin owner");
        assert_eq!(ctx.repo.name, "chutoro", "origin repo name");
        assert_eq!(ctx.branch, "feature-branch");
        assert_eq!(
            ctx.head_owner.as_deref(),
            Some("leynos"),
            "head owner still derived from origin"
        );
    }
}

#[test]
fn an_unavailable_locale_pattern_matches_nothing() {
    assert!(!is_utf8_locale(None, "en_GB.UTF-8"));
}

#[test]
fn a_compiled_locale_pattern_recognises_utf8() {
    assert!(is_utf8_locale(crate::UTF8_RE.as_ref(), "en_GB.UTF-8"));
    assert!(!is_utf8_locale(crate::UTF8_RE.as_ref(), "en_GB.ISO-8859-1"));
}

mod resolve_options_tests {
    //! Tests for mapping resolve command arguments into resolve options.

    use super::super::resolve_options;
    use crate::cli_args::GlobalArgs;
    use std::path::{Path, PathBuf};

    fn global_with_transcript(path: &str) -> GlobalArgs {
        GlobalArgs {
            transcript: Some(PathBuf::from(path)),
            ..GlobalArgs::default()
        }
    }

    #[test]
    fn forwards_transcript_path() {
        let global = global_with_transcript("graphql.jsonl");
        let options = resolve_options(
            &global,
            #[cfg(feature = "unstable-rest-resolve")]
            Some(String::from("reply")),
        );
        assert_eq!(
            options.transcript,
            Some(Path::new("graphql.jsonl")),
            "resolve must receive the configured transcript path"
        );
    }

    #[test]
    fn preserves_absent_transcript() {
        let global = GlobalArgs::default();
        let options = resolve_options(
            &global,
            #[cfg(feature = "unstable-rest-resolve")]
            None,
        );
        assert!(options.transcript.is_none(), "transcript should stay unset");
    }

    #[cfg(feature = "unstable-rest-resolve")]
    #[rstest::rstest]
    #[case::defaults(None, None, 10, 5)]
    #[case::overrides(Some(7), Some(3), 7, 3)]
    fn applies_rest_timeouts(
        #[case] http_timeout: Option<u64>,
        #[case] connect_timeout: Option<u64>,
        #[case] expected_timeout: u64,
        #[case] expected_connect_timeout: u64,
    ) {
        let global = GlobalArgs {
            http_timeout,
            connect_timeout,
            ..GlobalArgs::default()
        };
        let options = resolve_options(&global, Some(String::from("reply")));
        assert_eq!(
            options.timeout,
            std::time::Duration::from_secs(expected_timeout),
            "unexpected REST reply timeout"
        );
        assert_eq!(
            options.connect_timeout,
            std::time::Duration::from_secs(expected_connect_timeout),
            "unexpected REST connect timeout"
        );
        assert_eq!(
            options.message.as_deref(),
            Some("reply"),
            "reply message must be forwarded"
        );
    }
}

#[rstest]
#[case::empty(false)]
#[case::empty_with_outdated(true)]
fn a_missing_discussion_is_an_error(#[case] show_outdated: bool) {
    let result = super::select_discussion(Vec::new(), 42, show_outdated);
    assert!(
        matches!(
            result,
            Err(crate::VkError::CommentNotFound { comment_id: 42 })
        ),
        "an empty pull request must report the missing comment ID: {result:?}"
    );
}

#[test]
fn failed_outdated_hint_reports_output_failure() {
    let mut full = [];
    let failure = super::handle_empty_threads(full.as_mut_slice(), &[], Some(7))
        .expect_err("a full output sink cannot deliver the outdated hint");
    assert!(
        matches!(failure, crate::VkError::Io(ref source) if source.kind() == std::io::ErrorKind::WriteZero),
        "preserve the failed hint write: {failure:?}"
    );
}

struct BrokenPipeWriter;

impl Write for BrokenPipeWriter {
    fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct FlushFailureWriter;

impl Write for FlushFailureWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }
}

#[test]
fn outdated_hint_ignores_broken_pipe_from_write() {
    let result = super::handle_empty_threads(BrokenPipeWriter, &[], Some(7));
    assert!(
        result.is_ok(),
        "a closed output pipe is a successful exit: {result:?}"
    );
}

#[test]
fn outdated_hint_preserves_flush_failure() {
    let failure = super::handle_empty_threads(FlushFailureWriter, &[], Some(7))
        .expect_err("a flush error must be returned");
    assert!(
        matches!(failure, crate::VkError::Io(ref source) if source.kind() == io::ErrorKind::PermissionDenied),
        "the flush error kind must be preserved: {failure:?}"
    );
}

fn thread_with_comment(
    comment_id: u64,
    is_outdated: bool,
    is_resolved: bool,
) -> crate::ReviewThread {
    crate::ReviewThread {
        is_outdated,
        is_resolved,
        comments: crate::review_threads::CommentConnection {
            nodes: vec![crate::review_threads::ReviewComment {
                url: format!("https://github.com/o/r/pull/1#discussion_r{comment_id}"),
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    }
}

proptest! {
    #[test]
    fn discussion_selection_matches_comment_presence_and_visibility(
        comments in prop::collection::vec((1u64..=12, any::<bool>(), any::<bool>()), 0..12),
        comment_id in 1u64..=14,
        show_outdated in any::<bool>(),
    ) {
        let has_comment = comments.iter().any(|(id, _, _)| *id == comment_id);
        let expected_status = comments.iter().find(|(id, _, _)| *id == comment_id)
            .map(|(_, outdated, resolved)| (*outdated, *resolved));
        let threads = comments.into_iter().map(|(id, outdated, resolved)| {
            thread_with_comment(id, outdated, resolved)
        }).collect();
        let result = super::select_discussion(threads, comment_id, show_outdated);

        prop_assert_eq!(
            matches!(&result, Err(crate::VkError::CommentNotFound { comment_id: missing }) if *missing == comment_id),
            !has_comment,
            "missing is equivalent to no thread containing {}: {:?}", comment_id, result
        );
        match result {
            Err(error) => prop_assert!(
                !has_comment && matches!(error, crate::VkError::CommentNotFound { .. }),
                "only absent comments produce a not-found error: {error:?}"
            ),
            Ok(Some(thread)) => {
                prop_assert!(has_comment, "a returned thread contains comment {comment_id}");
                prop_assert!(
                    show_outdated || !thread.is_outdated,
                    "hidden outdated threads are not returned: {thread:?}"
                );
                prop_assert_eq!(
                    thread.comments.nodes.first().map(|comment| comment.url.ends_with(&format!("#discussion_r{comment_id}"))),
                    Some(true),
                    "the returned thread is the matching discussion"
                );
                prop_assert_eq!(
                    (thread.is_outdated, thread.is_resolved),
                    expected_status.expect("present matching discussion has status"),
                    "the returned thread preserves its generated status flags"
                );
            }
            Ok(None) => {
                prop_assert!(!show_outdated, "showing outdated discussions cannot hide a match");
                prop_assert_eq!(
                    expected_status.map(|(outdated, _)| outdated),
                    Some(true),
                    "a hidden result requires a present outdated matching thread"
                );
            }
        }
    }
}
