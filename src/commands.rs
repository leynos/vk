//! Command execution helpers for `vk`.
//!
//! This module owns the runtime flow for each subcommand, including token
//! resolution, API client setup, and rendering output to the terminal.

use crate::api::{Endpoint, build_graphql_client};
use crate::auth::resolve_github_token_in;
use crate::branch_pr::fetch_pr_for_branch;
use crate::cli_args::{GlobalArgs, IssueArgs, PrArgs, ResolveArgs};
use crate::ref_parser::{
    RepoInfo, is_fragment_only, parse_fragment_only, parse_issue_reference,
    parse_pr_thread_reference,
};

use crate::reviews::fetch_reviews;
use crate::{GraphQLClient, VkError, fetch_issue, fetch_review_threads_with_options, resolve};
use branch::resolve_branch_and_repo;
use ortho_config::EnvSource;
use output::{finish_output, write_issue, write_pr};
use tracing::warn;
#[cfg(feature = "unstable-rest-resolve")]
use tracing::{Instrument, debug_span};

#[cfg(feature = "unstable-rest-resolve")]
use std::time::Duration;

#[cfg(feature = "unstable-rest-resolve")]
use crate::github_request::{DEFAULT_CONNECT_TIMEOUT_SECS, DEFAULT_HTTP_TIMEOUT_SECS};

/// Reject timeout options on commands without a REST write.
pub(crate) fn reject_timeouts(global: &GlobalArgs) -> Result<(), VkError> {
    if global.http_timeout.is_some() || global.connect_timeout.is_some() {
        Err(VkError::UnsupportedTimeout)
    } else {
        Ok(())
    }
}

/// Context shared by the pull-request output and fetching stages.
struct PrContext {
    /// Repository containing the pull request.
    repo: RepoInfo,
    /// Pull request number.
    number: u64,
    /// Optional discussion comment used to narrow the output.
    comment_id: Option<u64>,
    /// GraphQL client used to fetch pull-request data.
    client: GraphQLClient,
}

/// Read only the endpoint used by the requested operation.
fn endpoint(env: &dyn EnvSource, key: &str) -> Result<Option<Endpoint>, VkError> {
    env.get(key)
        .map(|raw| {
            Endpoint::new(raw.to_str().ok_or(VkError::InvalidEndpoint)?).map_err(VkError::from)
        })
        .transpose()
}

/// Warn when authentication or a UTF-8 terminal locale is unavailable.
fn warn_on_missing_token_and_locale(token: &str, env: &dyn EnvSource) {
    if token.is_empty() {
        warn!("GitHub token not set, using anonymous API access");
    }
    if !locale_is_utf8(env) {
        warn!("terminal locale is not UTF-8; emojis may not render correctly");
    }
}

/// Resolve the PR reference, detecting from branch when necessary.
///
/// Handles three cases:
/// 1. No reference: detect PR from current branch
/// 2. Fragment only (`#discussion_r<ID>`): detect PR from branch, extract comment ID
/// 3. Full reference: use existing parsing
///
/// When auto-detecting from branch, uses the origin remote's repository owner
/// to disambiguate between multiple forks with the same branch name.
async fn resolve_pr_reference(
    reference: Option<&str>,
    default_repo: Option<&str>,
    client: &GraphQLClient,
) -> Result<(RepoInfo, u64, Option<u64>), VkError> {
    let comment = match reference {
        Some(input) if is_fragment_only(input) => Some(parse_fragment_only(input)?),
        Some(input) => return Ok(parse_pr_thread_reference(input, default_repo)?),
        None => None,
    };
    let ctx = resolve_branch_and_repo(default_repo, None)?;
    let number =
        fetch_pr_for_branch(client, &ctx.repo, &ctx.branch, ctx.head_owner.as_deref()).await?;
    Ok((ctx.repo, number, comment))
}

/// Resolve the reference before emitting any output.
async fn setup_pr_output(
    args: &PrArgs,
    global: &GlobalArgs,
    cli_token: Option<&str>,
    env: &dyn EnvSource,
) -> Result<PrContext, VkError> {
    let token = resolve_github_token_in(cli_token, global.github_token.as_deref(), env);
    warn_on_missing_token_and_locale(&token, env);
    let client = build_graphql_client(
        &token,
        global.transcript.as_deref(),
        &endpoint(env, "GITHUB_GRAPHQL_URL")?.unwrap_or_default(),
    )?;
    let (repo, number, comment) =
        resolve_pr_reference(args.reference.as_deref(), global.repo.as_deref(), &client).await?;
    Ok(PrContext {
        repo,
        number,
        comment_id: comment,
        client,
    })
}

/// Run the `pr` command and print pull request review threads.
///
/// Parameters:
/// - `args`: CLI arguments controlling PR behaviour and filtering.
/// - `global`: global CLI options, including repository defaults and transcript
///   output.
/// - `cli_token`: optional authentication token from the CLI.
///
/// Returns `Ok(())` on success or a `VkError` when the reference is invalid or
/// the API request fails. When a discussion comment ID is present, resolved
/// threads are included; otherwise unresolved threads are filtered by file.
pub async fn run_pr(
    args: PrArgs,
    global: &GlobalArgs,
    cli_token: Option<&str>,
    env: &dyn EnvSource,
) -> Result<(), VkError> {
    let PrContext {
        repo,
        number,
        comment_id: comment,
        client,
    } = setup_pr_output(&args, global, cli_token, env).await?;

    let selection = review::Selection {
        comment,
        files: &args.files,
        show_outdated: args.show_outdated,
    };
    let report = review::load(
        selection,
        |options| fetch_review_threads_with_options(&client, &repo, number, options),
        || fetch_reviews(&client, &repo, number),
    )
    .await?;
    finish_output(write_pr(&mut std::io::stdout().lock(), &report))
}

/// Run the `issue` command and print issue details.
///
/// Parameters:
/// - `args`: CLI arguments for selecting an issue reference.
/// - `global`: global CLI options, including repository defaults and transcript
///   output.
/// - `cli_token`: optional authentication token from the CLI.
///
/// Returns `Ok(())` on success or a `VkError` when the reference is invalid or
/// the API request fails.
pub async fn run_issue(
    args: IssueArgs,
    global: &GlobalArgs,
    cli_token: Option<&str>,
    env: &dyn EnvSource,
) -> Result<(), VkError> {
    let reference = args
        .reference
        .as_deref()
        .ok_or(crate::ref_parser::ReferenceError::InvalidRef)?;
    let (repo, number) = parse_issue_reference(reference, global.repo.as_deref())?;
    let token = resolve_github_token_in(cli_token, global.github_token.as_deref(), env);
    warn_on_missing_token_and_locale(&token, env);

    let client = build_graphql_client(
        &token,
        global.transcript.as_deref(),
        &endpoint(env, "GITHUB_GRAPHQL_URL")?.unwrap_or_default(),
    )?;
    let issue = fetch_issue(&client, &repo, number).await?;

    finish_output(write_issue(&mut std::io::stdout().lock(), &issue))
}

/// Reject resolve-only option combinations before parsing or authentication.
///
/// Keep this private to the command edge: other commands have different
/// feature and timeout contracts.
fn validate_resolve_settings(args: &ResolveArgs, global: &GlobalArgs) -> Result<(), VkError> {
    if !cfg!(feature = "unstable-rest-resolve") && args.message.is_some() {
        return Err(VkError::ReplyUnavailable);
    }
    if args
        .message
        .as_deref()
        .is_none_or(|body| body.trim().is_empty())
    {
        reject_timeouts(global)?;
    }
    Ok(())
}

/// Run the `resolve` command to resolve a pull request comment.
///
/// Parameters:
/// - `args`: CLI arguments containing the discussion reference and message.
/// - `global`: global CLI options, including repository defaults, transcript
///   output, and timeouts.
/// - `cli_token`: optional authentication token from the CLI.
///
/// Returns `Ok(())` on success or a `VkError` when the reference is invalid or
/// authentication is missing. The message is used only when the
/// `unstable-rest-resolve` feature is enabled, and HTTP timeout settings are
/// applied to that flow.
pub async fn run_resolve(
    args: ResolveArgs,
    global: &GlobalArgs,
    cli_token: Option<&str>,
    env: &dyn EnvSource,
) -> Result<(), VkError> {
    validate_resolve_settings(&args, global)?;
    let (repo, number, comment) =
        parse_pr_thread_reference(&args.reference, global.repo.as_deref())?;
    let comment_id = comment.ok_or(crate::ref_parser::ReferenceError::InvalidRef)?;
    let token = resolve_github_token_in(cli_token, global.github_token.as_deref(), env);
    if token.is_empty() {
        return Err(VkError::MissingAuth);
    }
    #[cfg(feature = "unstable-rest-resolve")]
    let rest_endpoint = if args
        .message
        .as_deref()
        .is_some_and(|body| !body.trim().is_empty())
    {
        endpoint(env, "GITHUB_API_URL")?
    } else {
        None
    };
    let gql = build_graphql_client(
        &token,
        global.transcript.as_deref(),
        &endpoint(env, "GITHUB_GRAPHQL_URL")?.unwrap_or_default(),
    )?;
    let reference = resolve::CommentRef {
        repo: &repo,
        pull_number: number,
        comment_id,
    };
    #[cfg(feature = "unstable-rest-resolve")]
    let reply = async move {
        let Some(body) = args
            .message
            .as_deref()
            .filter(|body| !body.trim().is_empty())
        else {
            return Ok(false);
        };
        let rest_client = resolve::rest::RestClient::new(
            &token,
            rest_endpoint.as_ref().map(Endpoint::as_str),
            Duration::from_secs(global.http_timeout.unwrap_or(DEFAULT_HTTP_TIMEOUT_SECS)),
            Duration::from_secs(
                global
                    .connect_timeout
                    .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS),
            ),
        )?;
        resolve::rest::post_reply(&rest_client, reference, body)
            .instrument(debug_span!("post_reply"))
            .await
    };
    #[cfg(not(feature = "unstable-rest-resolve"))]
    let reply = std::future::ready(Ok(false));
    // Bound the command future's stack footprint after composing three async effects.
    Box::pin(resolve::resolve_comment(
        reference,
        resolve::graphql::get_thread_id(&gql, reference),
        reply,
        async |thread| resolve::graphql::resolve_thread(&gql, thread).await,
    ))
    .await
}

/// Return whether `value` names a UTF-8 locale according to `pattern`.
///
/// `None` stands for a pattern that failed to compile, which matches nothing.
fn is_utf8_locale(pattern: Option<&regex::Regex>, value: &str) -> bool {
    pattern.is_some_and(|re| re.is_match(value))
}

/// Return whether the first configured locale variable is UTF-8.
fn locale_is_utf8(env: &dyn EnvSource) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .find_map(|key| env.get(key).and_then(|value| value.into_string().ok()))
        .is_some_and(|value| is_utf8_locale(crate::UTF8_RE.as_ref(), &value))
}

mod branch;
mod output;
pub(crate) mod review;
#[cfg(test)]
mod tests;
