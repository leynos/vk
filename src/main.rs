//! CLI grammar, error types, and the command execution entry point.

mod agent_context;
pub mod api;
mod auth;
#[path = "bool_predicates_lib.rs"]
mod bool_predicates;
mod bounded_http;
mod boxed;
mod branch_pr;
mod cli_args;
mod cli_common;
mod commands;
mod config_loader;
mod diff;
mod fs_access;
mod github_rate_limit;
mod github_request;
mod html;
mod http_status;
mod issues;
#[cfg(test)]
mod main_tests;
mod printer;
mod ref_parser;
mod reply;
mod resolve;
mod review_threads;
mod reviews;
mod summary;
#[cfg(test)]
mod test_utils;
mod watch;

pub use crate::api::GraphQLClient;
pub use issues::{Issue, fetch_issue};
pub use review_threads::{
    CommentConnection, FetchOptions, PageInfo, ReviewComment, ReviewThread, User,
    exclude_outdated_threads, fetch_review_threads_with_options, filter_outdated_threads,
    filter_threads_by_files,
};

use crate::cli_args::{
    ContextArgs, GlobalArgs, IssueArgs, PrArgs, ReplyArgs, ResolveArgs, WatchArgs,
};
use clap::{CommandFactory, Parser, Subcommand};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::sync::{Arc, LazyLock};
use thiserror::Error;

mod dispatch;

use dispatch::dispatch;

/// Supported top-level command-line subcommands.
#[derive(Subcommand, Deserialize, Serialize, Clone, Debug)]
enum Commands {
    /// Show unresolved pull request comments
    ///
    /// When invoked without arguments, detects the PR associated with the
    /// current Git branch. Passing a `#discussion_r<ID>` fragment shows only
    /// that discussion thread, auto-detecting the PR when no number or URL
    /// is provided. When a fragment is given, both resolved and unresolved
    /// threads are searched. Without a fragment, only unresolved threads are
    /// shown.
    Pr(PrArgs),
    /// Read a GitHub issue (todo)
    Issue(IssueArgs),
    /// Resolve a pull request comment.
    ///
    /// The reference must include a fragment of the form `#discussion_r<ID>`
    Resolve(ResolveArgs),
    /// Reply to one GitHub comment using the dedicated posting identity.
    Reply(ReplyArgs),
    /// Watch CI for a pull request revision and report a verdict.
    ///
    /// Authenticates only as a GitHub App installation, never with a
    /// personal token. Exit codes: 0 satisfied, 1 checks failed, 2 usage,
    /// 3 authentication, 4 superseded, 5 observation unavailable, 8 timeout,
    /// 130 interrupted.
    Watch(WatchArgs),
    /// Describe every command for an agent, as JSON.
    ///
    /// The document lists each command's inputs, output modes, and exit
    /// classes. It is assembled from the same grammar the parser uses.
    Context(ContextArgs),
}

/// Parsed command-line arguments for the `vk` binary.
#[derive(Debug, Parser)]
#[command(
    name = "vk",
    about = "View Komments - show unresolved PR comments",
    version,
    subcommand_required = true,
    arg_required_else_help = true
)]
struct Cli {
    /// Path to an explicit configuration file.
    ///
    /// The global loader reads the same process arguments and forwards this
    /// selector to `OrthoConfig` discovery, where it is a required candidate.
    /// Subcommand configuration reads the selected file's `[cmds.<name>]`
    /// sections from the same file chain.
    #[arg(long, value_name = "PATH", hide = true, global = true)]
    config_path: Option<std::path::PathBuf>,
    /// Subcommand to execute.
    #[command(subcommand)]
    command: crate::Commands,
    /// Global options shared by every subcommand.
    #[command(flatten)]
    global: GlobalArgs,
}

/// Shared ownership wrapper for configuration errors.
type SharedConfigError = Arc<ortho_config::OrthoError>;

/// Error type for the `vk` binary.
///
/// Box large payloads to keep the error small.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum VkError {
    /// The selected command has no REST write deadline.
    #[error("--http-timeout and --connect-timeout require reply or a REST resolve message")]
    UnsupportedTimeout,
    /// The endpoint is unsuitable for authenticated requests.
    #[error("invalid API endpoint (expected HTTPS or loopback HTTP)")]
    InvalidEndpoint,
    /// The repository could not be determined from the available references.
    #[error("unable to determine repository")]
    RepoNotFound,
    /// A GitHub request failed while running the named operation.
    #[error("request failed when running {context}: {source}")]
    RequestContext {
        /// Operation being performed when the request failed.
        context: Box<str>,
        /// Underlying request error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A completed GraphQL request failed with an HTTP status.
    #[error("HTTP status {0}: {1}")]
    HttpStatus(u16, Box<str>),
    /// A supplied repository or pull-request reference is invalid.
    #[error("invalid reference")]
    InvalidRef,
    /// This build cannot honour a requested reply.
    #[error("resolve --message unavailable in this build. Use vk reply first")]
    ReplyUnavailable,
    /// The repository is in detached HEAD state and has no branch to inspect.
    #[error("cannot auto-detect PR: repository is in detached HEAD state")]
    DetachedHead,
    /// No GitHub token was supplied for an operation that requires one.
    #[error("GitHub token not set")]
    MissingAuth,
    /// A pull-request number could not be parsed or is outside the valid range.
    #[error("pull request number out of range")]
    InvalidNumber,
    /// A URL contained an unexpected resource segment.
    #[error("expected URL path segment in {expected:?}, found '{found}'")]
    WrongResourceType {
        /// Resource segments accepted at this location.
        expected: &'static [&'static str],
        /// Resource segment found in the supplied URL.
        found: Box<str>,
    },
    /// A review thread did not contain the expected comment path.
    #[error("missing comment path at index {index} in thread {thread_id}")]
    EmptyCommentPath {
        /// Review-thread identifier containing the missing path.
        thread_id: Box<str>,
        /// Position at which the path segment was expected.
        index: usize,
    },
    /// A requested review comment was not found.
    #[error("comment {comment_id} not found")]
    CommentNotFound {
        /// Identifier of the missing comment.
        comment_id: u64,
    },
    /// No pull request was found for the supplied branch.
    #[error("no pull request found for branch '{branch}'")]
    NoPrForBranch {
        /// Branch for which no pull request exists.
        branch: Box<str>,
    },
    /// An API request or local processing step failed with a textual diagnostic.
    ///
    /// This includes unsuccessful API responses and local failures such as
    /// request serialization errors or pagination exceeding its page limit.
    #[error("bad response: {0}")]
    BadResponse(Box<str>),
    /// The API returned no data for a successful GraphQL operation.
    #[error("empty GraphQL response (status {status}) for {operation}: {snippet}")]
    EmptyResponse {
        /// HTTP status returned by the API.
        status: u16,
        /// GraphQL operation that produced the response.
        operation: Box<str>,
        /// Bounded response excerpt retained for diagnostics.
        snippet: Box<str>,
    },
    /// The API response could not be deserialized.
    #[error("malformed response (status {status}): {message} | snippet:{snippet}")]
    BadResponseSerde {
        /// HTTP status returned by the API.
        status: u16,
        /// Deserialization error message.
        message: Box<str>,
        /// Bounded response excerpt retained for diagnostics.
        snippet: Box<str>,
    },
    /// The API returned one or more GraphQL errors.
    #[error("API errors: {0}")]
    ApiErrors(Box<str>),
    /// An I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] Box<std::io::Error>),
    /// Configuration loading or validation failed.
    #[error("configuration error: {0}")]
    Config(#[from] SharedConfigError),
}

/// Implement `From<$source>` for `VkError` by boxing the source into `$variant`.
macro_rules! boxed_error_from {
    ($source:ty, $variant:ident) => {
        impl From<$source> for VkError {
            fn from(source: $source) -> Self {
                Self::$variant(Box::new(source))
            }
        }
    };
}

boxed_error_from!(std::io::Error, Io);

impl From<ortho_config::OrthoError> for VkError {
    fn from(source: ortho_config::OrthoError) -> Self {
        Self::Config(Arc::new(source))
    }
}

/// Pattern that recognizes UTF-8 locale identifiers.
///
/// The pattern is a literal checked by `utf8_re_compiles`; a build failure would
/// leave `None`, which matches nothing.
pub(crate) static UTF8_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\bUTF-?8\b").ok());

/// Build the runtime explicitly rather than through `#[tokio::main]`, whose
/// expansion panics when the runtime cannot be built; a failure is reported as
/// an ordinary `VkError` instead.
fn main() -> Result<(), VkError> {
    run_on(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build(),
    )
}

/// Run the program on `runtime`, or report that it could not be built.
///
/// The build result is a parameter so tests can supply a failure.
fn run_on(runtime: std::io::Result<tokio::runtime::Runtime>) -> Result<(), VkError> {
    runtime?.block_on(run())
}

/// Parse the command line, run the selected subcommand and exit with the code
/// that classifies a failure.
async fn run() -> Result<(), VkError> {
    let raw_arguments: Vec<OsString> = std::env::args_os().collect();
    let early_mode = cli_common::early_mode::detect(&Cli::command(), &raw_arguments);
    if !early_mode.is_reply {
        init_tracing(early_mode);
    }
    let Cli {
        command,
        global: global_cli,
        config_path,
    } = match Cli::try_parse_from(&raw_arguments) {
        Ok(cli) => cli,
        Err(error) => exit_on_parse_failure(early_mode, &error),
    };

    if let Err(error) = dispatch(
        Arc::new(ortho_config::ProcessEnv),
        std::env::args_os(),
        command,
        global_cli,
        config_path.as_deref(),
    )
    .await
    {
        exit_on_failure(early_mode, &error);
    }
    Ok(())
}

/// Watch a pull request on the process's own streams, exiting with the
/// code that classifies the outcome unless the watch was satisfied.
async fn run_watch(invocation: &watch::Invocation<'_>) -> Result<(), VkError> {
    // The handles are left unlocked: an observation spans awaits, and a
    // held lock would block log events written from other threads.
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    let mut streams = watch::Streams {
        is_stdout_terminal: std::io::IsTerminal::is_terminal(&stdout),
        stdout: &mut stdout,
        stderr: &mut stderr,
    };
    let exit_code = watch::run(invocation, &ortho_config::ProcessEnv, &mut streams).await;
    exit_unless_success(exit_code);
    Ok(())
}

/// Report a failed sub-command and exit with the code that classifies it.
fn exit_on_failure(early_mode: cli_common::early_mode::EarlyMode, error: &VkError) -> ! {
    if early_mode.is_watch {
        let code = watch::startup_failure_exit(early_mode, error, &mut std::io::stderr().lock());
        std::process::exit(code.into());
    }
    eprintln!("Error: {error}");
    let code = match error {
        VkError::MissingAuth | VkError::ReplyUnavailable | VkError::UnsupportedTimeout => 2,
        VkError::CommentNotFound { .. } => 3,
        _ => 1,
    };
    std::process::exit(code);
}

/// Install the tracing subscriber, keeping machine-framed stderr clean.
///
/// `watch --json` promises that stderr holds at most one diagnostic document,
/// so log events are written there only when `RUST_LOG` asks for them.
fn init_tracing(early_mode: cli_common::early_mode::EarlyMode) {
    let is_machine_framed = early_mode.is_watch && early_mode.wants_json;
    if is_machine_framed && std::env::var_os("RUST_LOG").is_none() {
        return;
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
}

/// Preserve JSON diagnostics on grammar errors for both machine-readable commands.
fn exit_on_parse_failure(early_mode: cli_common::early_mode::EarlyMode, error: &clap::Error) -> ! {
    if early_mode.is_reply && error.use_stderr() {
        std::process::exit(reply::entry::usage(early_mode.wants_json).into());
    }
    watch::parse_failure_exit(early_mode, error, &mut std::io::stderr().lock())
        .map_or_else(|| error.exit(), |code| std::process::exit(code.into()))
}

/// Exit with a non-zero `code`, or continue to a normal return for zero.
fn exit_unless_success(code: u8) {
    if code != 0 {
        std::process::exit(code.into());
    }
}
