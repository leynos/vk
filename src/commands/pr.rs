//! Pull-request comment listing for the `pr` subcommand.

use std::io::Write;

use super::RepositoryCommand;
use termimad::MadSkin;
use tracing::error;

use super::auth::{AppCommand, CommandIdentity, token_scope};
use super::branch::{BranchContext, resolve_branch_and_repo};
use super::output::{handle_banner, is_broken_pipe_kind, print_reviews_block, print_threads_block};
use super::{build_graphql_client, warn_on_locale, warn_on_missing_token};
use crate::api::GraphqlExecutor;
use crate::branch_pr::fetch_pr_for_branch_with;
use crate::cli_args::PrArgs;
use crate::github_app::permissions::PR_COMMAND_PERMISSIONS;
use crate::identifiers::{CommentId, ResourceNumber};
use crate::ref_parser::{
    DefaultRepo, RepoInfo, discover_repository, is_fragment_only, parse_fragment_only,
    parse_pr_thread_reference, resolve_repository,
};
use crate::review_threads::{fetch_review_threads_with_executor, thread_for_comment};
use crate::reviews::{PullRequestReview, fetch_reviews_with};
use crate::summary::{
    print_comments_banner, print_end_banner, print_start_banner, print_summary, summarize_files,
};
use crate::{FetchOptions, ReviewThread, VkError, filter_threads_by_files};

/// A pull request reference resolved locally before any API client is built.
enum PreparedReference {
    /// A fully parsed reference, needing no branch lookup.
    Resolved {
        /// Repository containing the pull request.
        repo: RepoInfo,
        /// Pull request number.
        number: ResourceNumber,
        /// Optional discussion comment to show.
        comment: Option<CommentId>,
    },
    /// A reference that needs the current branch's pull request looked up.
    FromBranch {
        /// Branch and repository context from the local checkout.
        context: BranchContext,
        /// Optional discussion comment to show.
        comment: Option<CommentId>,
    },
}

/// Classify a PR reference without making API requests.
async fn prepare_reference(
    reference: Option<&str>,
    default_repo: DefaultRepo<'_>,
) -> Result<PreparedReference, VkError> {
    match reference {
        None => Ok(PreparedReference::FromBranch {
            context: resolve_branch_and_repo(default_repo, None).await?,
            comment: None,
        }),
        Some(input) if is_fragment_only(input) => {
            let comment =
                CommentId::parse(parse_fragment_only(input)?).ok_or(VkError::InvalidRef)?;
            Ok(PreparedReference::FromBranch {
                context: resolve_branch_and_repo(default_repo, None).await?,
                comment: Some(comment),
            })
        }
        Some(input) => {
            let (explicit, number, comment) = parse_pr_thread_reference(input, default_repo)?;
            let number = ResourceNumber::parse(number).ok_or(VkError::InvalidNumber)?;
            let comment = comment
                .map(|id| CommentId::parse(id).ok_or(VkError::InvalidRef))
                .transpose()?;
            let repo = resolve_repository(explicit, || discover_repository(None)).await?;
            Ok(PreparedReference::Resolved {
                repo,
                number,
                comment,
            })
        }
    }
}

/// Borrow the repository a prepared reference targets.
fn prepared_repo(prepared: &PreparedReference) -> &RepoInfo {
    match prepared {
        PreparedReference::Resolved { repo, .. } => repo,
        PreparedReference::FromBranch { context, .. } => &context.repo,
    }
}

/// A pull request resolved for the current invocation.
struct ResolvedPr {
    /// Repository containing the pull request.
    repo: RepoInfo,
    /// Pull request number.
    number: ResourceNumber,
    /// Optional discussion comment to show.
    comment: Option<CommentId>,
}

/// Resolve a prepared reference through `client`.
async fn resolve_reference<E: GraphqlExecutor + ?Sized>(
    prepared: PreparedReference,
    client: &E,
) -> Result<ResolvedPr, VkError> {
    match prepared {
        PreparedReference::Resolved {
            repo,
            number,
            comment,
        } => Ok(ResolvedPr {
            repo,
            number,
            comment,
        }),
        PreparedReference::FromBranch { context, comment } => {
            let number = fetch_pr_for_branch_with(
                client,
                &context.repo,
                &context.branch,
                context.head_owner.as_deref(),
            )
            .await?;
            Ok(ResolvedPr {
                repo: context.repo,
                number: ResourceNumber::parse(number).ok_or(VkError::InvalidNumber)?,
                comment,
            })
        }
    }
}

/// Fetch threads and reviews, then render them for `resolved`.
async fn finish_pr<E: GraphqlExecutor + ?Sized>(
    args: &PrArgs,
    resolved: &ResolvedPr,
    client: &E,
) -> Result<(), VkError> {
    // When a discussion fragment is given, fetch ALL threads (resolved + unresolved)
    // and filter to the specific thread. Otherwise, fetch only unresolved threads
    // and apply file filters.
    let include_resolved = resolved.comment.is_some();
    let threads = fetch_review_threads_with_executor(
        client,
        &resolved.repo,
        resolved.number.get(),
        FetchOptions {
            include_resolved,
            include_outdated: args.show_outdated,
        },
    )
    .await
    .map(|threads| {
        if let Some(comment_id) = resolved.comment {
            thread_for_comment(threads, comment_id.get())
                .into_iter()
                .collect()
        } else {
            filter_threads_by_files(threads, &args.files)
        }
    })?;

    if threads.is_empty() {
        handle_empty_threads(&args.files, resolved.comment)?;
        return Ok(());
    }

    let reviews = fetch_reviews_with(client, &resolved.repo, resolved.number.get()).await?;
    generate_pr_output(threads, reviews);
    Ok(())
}

/// Print an appropriate message when no threads match and append the end banner.
#[expect(
    clippy::unnecessary_wraps,
    reason = "returns Result for interface symmetry"
)]
fn handle_empty_threads(files: &[String], comment: Option<CommentId>) -> Result<(), VkError> {
    let msg = match (comment.is_some(), files.is_empty()) {
        (true, _) => "No unresolved comments in the requested discussion.",
        (false, true) => "No unresolved comments.",
        (false, false) => "No unresolved comments for the specified files.",
    };
    if let Err(e) = writeln!(std::io::stdout().lock(), "{msg}") {
        if is_broken_pipe_kind(e.kind()) {
            return Ok(());
        }
        error!("error writing empty state: {e}");
    }
    if handle_banner(print_end_banner, "end") {
        return Ok(());
    }
    Ok(())
}

/// Render the summary, reviews and threads, then print the closing banner.
fn generate_pr_output(threads: Vec<ReviewThread>, reviews: Vec<PullRequestReview>) {
    let summary = summarize_files(&threads);
    print_summary(&summary);

    let skin = MadSkin::default();
    if print_reviews_block(&skin, reviews) {
        return;
    }

    // Stop if the comments banner cannot be written, usually indicating stdout
    // has been closed, as printing threads would also fail.
    if handle_banner(print_comments_banner, "comments") {
        return;
    }

    if print_threads_block(&skin, threads) {
        return;
    }

    let _ = handle_banner(print_end_banner, "end");
}

/// Run the `pr` command and print pull request review threads.
///
/// Parameters:
/// - `args`: CLI arguments controlling PR behaviour and filtering.
/// - `inputs`: parsed repository, merged options, CLI token and environment.
///
/// Returns `Ok(())` on success or a `VkError` when the reference is invalid or
/// the API request fails. When a discussion comment ID is present, resolved
/// threads are included; otherwise unresolved threads are filtered by file.
pub async fn run_pr(args: PrArgs, inputs: RepositoryCommand<'_>) -> Result<(), VkError> {
    let RepositoryCommand {
        global,
        default_repo,
        cli_token,
        env,
    } = inputs;
    let identity = CommandIdentity::select(cli_token, global.github_token.as_deref(), env)?;
    match identity {
        CommandIdentity::Personal(token) => {
            warn_on_missing_token(&token);
            warn_on_locale(env);
            if handle_banner(print_start_banner, "start") {
                return Ok(());
            }
            let client = build_graphql_client(&token, global.transcript.as_ref())?;
            let prepared = prepare_reference(args.reference.as_deref(), default_repo).await?;
            let resolved = resolve_reference(prepared, &client).await?;
            finish_pr(&args, &resolved, &client).await
        }
        CommandIdentity::App(host) => {
            warn_on_locale(env);
            if handle_banner(print_start_banner, "start") {
                return Ok(());
            }
            let prepared = prepare_reference(args.reference.as_deref(), default_repo).await?;
            let app = AppCommand::new(host, env, global.transcript.as_ref())?;
            let scope_repo = prepared_repo(&prepared).clone();
            let client = app
                .graphql(token_scope(&scope_repo, PR_COMMAND_PERMISSIONS))
                .await?;
            let resolved = resolve_reference(prepared, &client).await?;
            finish_pr(&args, &resolved, &client).await
        }
    }
}
