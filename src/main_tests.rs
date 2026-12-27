//! Tests for the `vk` binary entry point and top-level rendering behaviour.

use super::*;
use crate::printer::{write_comment_body, write_review, write_thread};
use crate::reviews::PullRequestReview;
use chrono::Utc;
use ortho_config::OrthoConfig;
use rstest::{fixture, rstest};
use std::ffi::OsString;
use std::sync::Arc;
use termimad::MadSkin;

/// Parse CLI arguments and extract `PrArgs` from the `Pr` subcommand.
///
/// # Panics
///
/// Panics if parsing fails or if the command is not `Commands::Pr`.
fn parse_pr_args(args: &[&str]) -> PrArgs {
    let cli = Cli::try_parse_from(args).expect("parse cli");
    match cli.command {
        Commands::Pr(pr_args) => pr_args,
        _ => panic!("expected Pr command, got different variant"),
    }
}

/// Parse CLI arguments and extract `ResolveArgs` from the `Resolve`
/// subcommand.
///
/// # Panics
///
/// Panics if parsing fails or if the command is not `Commands::Resolve`.
fn parse_resolve_args(args: &[&str]) -> ResolveArgs {
    let cli = Cli::try_parse_from(args).expect("parse cli");
    match cli.command {
        Commands::Resolve(resolve_args) => resolve_args,
        _ => panic!("expected Resolve command, got different variant"),
    }
}

#[rstest]
#[case::repo(("--repo", "foo/bar"), Some("foo/bar"), None)]
#[case::token(("--github-token", "token"), None, Some("token"))]
fn cli_loads_global_flags(
    #[case] flag_and_value: (&str, &str),
    #[case] expected_repo: Option<&str>,
    #[case] expected_github_token: Option<&str>,
) {
    let (flag, value) = flag_and_value;
    let cli = Cli::try_parse_from(["vk", flag, value, "pr", "1"]).expect("parse cli");
    assert_eq!(cli.global.repo.as_deref(), expected_repo);
    assert_eq!(cli.global.github_token.as_deref(), expected_github_token);
}

fn assert_is_send_sync<T: Send + Sync>() {}

/// Holds the configuration error produced by an invalid `VK_HTTP_TIMEOUT`.
struct InvalidTimeoutError {
    error: Arc<ortho_config::OrthoError>,
}

/// Load `GlobalArgs` from an injected environment in which `VK_HTTP_TIMEOUT`
/// is invalid.
///
/// # Panics
///
/// Panics if `GlobalArgs::load_from_iter_with_env` unexpectedly succeeds.
#[fixture]
fn invalid_http_timeout_error() -> InvalidTimeoutError {
    let env = ortho_config::MapEnv::new().with_var("VK_HTTP_TIMEOUT", "not-a-number");
    let error =
        GlobalArgs::load_from_iter_with_env(std::iter::once(OsString::from("vk")), Arc::new(env))
            .expect_err("invalid VK_HTTP_TIMEOUT should fail");
    InvalidTimeoutError { error }
}

#[test]
fn vk_error_is_send_and_sync() {
    assert_is_send_sync::<VkError>();
}

#[rstest]
fn vk_error_config_from_arc_preserves_allocation(invalid_http_timeout_error: InvalidTimeoutError) {
    let err = invalid_http_timeout_error.error;
    let original = err.clone();
    let converted: VkError = err.into();
    match converted {
        VkError::Config(stored) => assert!(
            Arc::ptr_eq(&stored, &original),
            "conversion from Arc should preserve the original allocation"
        ),
        other => panic!("expected VkError::Config, got {other:?}"),
    }
}

#[rstest]
fn vk_error_config_from_owned_ortho_error_wraps_in_arc(
    invalid_http_timeout_error: InvalidTimeoutError,
) {
    let err =
        Arc::try_unwrap(invalid_http_timeout_error.error).expect("unique ortho_config error Arc");
    let converted: VkError = err.into();
    match converted {
        VkError::Config(stored) => assert_eq!(
            Arc::strong_count(&stored),
            1,
            "owned OrthoError conversion should produce a single-owner Arc"
        ),
        other => panic!("expected VkError::Config, got {other:?}"),
    }
}

#[test]
fn cli_requires_subcommand() {
    assert!(Cli::try_parse_from(["vk"]).is_err());
}

#[test]
fn pr_subcommand_parses() {
    let args = parse_pr_args(&["vk", "pr", "123"]);
    assert_eq!(args.reference.as_deref(), Some("123"));
    assert_eq!(args.files.len(), 0);
}

#[test]
fn pr_subcommand_parses_files() {
    let args = parse_pr_args(&["vk", "pr", "123", "src/lib.rs", "README.md"]);
    assert_eq!(args.reference.as_deref(), Some("123"));
    assert_eq!(args.files, ["src/lib.rs", "README.md"]);
}

#[test]
fn pr_subcommand_parses_without_reference() {
    let args = parse_pr_args(&["vk", "pr"]);
    assert!(args.reference.is_none());
    assert_eq!(args.files.len(), 0);
}

#[test]
fn pr_subcommand_parses_fragment_only() {
    let args = parse_pr_args(&["vk", "pr", "#discussion_r123"]);
    assert_eq!(args.reference.as_deref(), Some("#discussion_r123"));
}

#[test]
fn pr_subcommand_parses_url() {
    let args = parse_pr_args(&[
        "vk",
        "pr",
        "https://github.com/owner/repo/pull/42#discussion_r99",
    ]);
    assert_eq!(
        args.reference.as_deref(),
        Some("https://github.com/owner/repo/pull/42#discussion_r99")
    );
}

#[test]
fn issue_subcommand_parses() {
    let cli = Cli::try_parse_from(["vk", "issue", "123"]).expect("parse cli");
    match cli.command {
        Commands::Issue(args) => assert_eq!(args.reference.as_deref(), Some("123")),
        _ => panic!("wrong variant"),
    }
}

#[rstest]
#[case(&["vk", "resolve", "83#discussion_r1"], None)]
#[case(&["vk", "resolve", "83#discussion_r1", "-m", "done"], Some("done"))]
fn resolve_subcommand_parses(#[case] argv: &[&str], #[case] expected_message: Option<&str>) {
    let args = parse_resolve_args(argv);
    assert_eq!(args.reference, "83#discussion_r1");
    assert_eq!(args.message.as_deref(), expected_message);
}

#[test]
fn version_flag_displays_version() {
    let err = Cli::try_parse_from(["vk", "--version"]).expect_err("display version");
    assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
    assert!(err.to_string().contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn write_thread_emits_diff_once() {
    let diff = "@@ -1 +1 @@\n-old\n+new\n";
    let c1 = ReviewComment {
        diff_hunk: diff.into(),
        url: "http://u1".into(),
        ..Default::default()
    };
    let c2 = ReviewComment {
        diff_hunk: diff.into(),
        url: "http://u2".into(),
        ..Default::default()
    };
    let thread = ReviewThread {
        comments: CommentConnection {
            nodes: vec![c1, c2],
            ..Default::default()
        },
        ..Default::default()
    };
    let skin = MadSkin::default();
    let mut buf = Vec::new();
    write_thread(&mut buf, &skin, &thread).expect("write thread");
    let out = String::from_utf8(buf).expect("utf8");
    assert_eq!(out.matches("|-old").count(), 1);
    assert_eq!(out.matches("wrote:").count(), 2);
}

#[test]
fn comment_body_collapses_details() {
    let comment = ReviewComment {
        body: "<details><summary>note</summary>hidden</details>".into(),
        ..Default::default()
    };
    let skin = MadSkin::default();
    let mut buf = Vec::new();
    write_comment_body(&mut buf, &skin, &comment).expect("write comment");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(out.contains("\u{25B6} note"));
    assert!(!out.contains("hidden"));
}

#[test]
fn review_body_collapses_details() {
    let review = PullRequestReview {
        body: "<details><summary>hello</summary>bye</details>".into(),
        submitted_at: Some(Utc::now()),
        state: "APPROVED".into(),
        author: None,
    };
    let skin = MadSkin::default();
    let mut buf = Vec::new();
    write_review(&mut buf, &skin, &review).expect("write review");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(out.contains("\u{25B6} hello"));
    assert!(!out.contains("bye"));
}

#[test]
fn utf8_re_compiles() {
    assert!(UTF8_RE.is_some(), "the UTF-8 locale pattern must compile");
}

#[test]
fn a_failed_runtime_build_is_reported_as_an_io_error() {
    let failure = Err(std::io::Error::other("cannot build the runtime"));

    let result = run_on(failure);

    assert!(matches!(result, Err(VkError::Io(_))), "got {result:?}");
}

#[rstest]
#[case(VkError::Reference(ref_parser::ReferenceError::InvalidRef), 2)]
#[case(VkError::Reference(ref_parser::ReferenceError::DetachedHead), 2)]
#[case(VkError::ResourceNotFound(MissingResource::Issue(2)), 3)]
#[case(VkError::TruncatedDiscussion { comment_id: 42 }, 1)]
#[case(VkError::IncompleteDiscussion { comment_id: 42 }, 1)]
#[case(VkError::MissingResolveResult { thread_id: "thread-42".into() }, 1)]
#[case(VkError::Pagination(crate::api::PaginationError::RepeatedCursor), 1)]
#[case(VkError::MissingAuth, 2)]
#[case(VkError::InvalidEndpoint, 2)]
#[case(VkError::UnsupportedTimeout, 2)]
#[case(VkError::ReplyUnavailable, 2)]
#[case(VkError::HttpStatus(401, "Unauthorized".into()), 1)]
#[case(VkError::InvalidNumber, 2)]
#[case(VkError::ResourceNotFound(MissingResource::Comment(42)), 3)]
#[case(VkError::ResourceNotFound(MissingResource::Branch("topic".into())), 3)]
#[case(VkError::from(std::io::Error::other("output")), 1)]
#[case(VkError::Context(agent_context::ContextError::Unknown("unknown")), 1)]
fn command_failures_have_stable_exits(#[case] error: VkError, #[case] expected: u8) {
    assert_eq!(exit_code(&error), expected, "wrong exit for {error:?}");
}
