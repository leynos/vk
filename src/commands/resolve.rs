//! Review-comment resolution for the `resolve` subcommand.

use super::RepositoryCommand;

use super::auth::{AppCommand, CommandIdentity, token_scope};
use crate::VkError;
use crate::cli_args::ResolveArgs;
use crate::github_app::permissions::RESOLVE_COMMAND_PERMISSIONS;
use crate::identifiers::{CommentId, ResourceNumber};
use crate::ref_parser::{discover_repository, parse_pr_thread_reference, resolve_repository};
use crate::resolve::{self, CommentRef};

#[cfg(feature = "unstable-rest-resolve")]
use std::time::Duration;

/// Default total HTTP timeout for REST comment resolution, in seconds.
#[cfg(feature = "unstable-rest-resolve")]
const DEFAULT_HTTP_TIMEOUT_SECS: u64 = 10;
/// Default connection timeout for REST comment resolution, in seconds.
#[cfg(feature = "unstable-rest-resolve")]
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 5;

/// Run the `resolve` command to resolve a pull request comment.
///
/// Parameters:
/// - `args`: CLI arguments containing the discussion reference and message.
/// - `inputs`: parsed repository, merged options, CLI token and environment.
///
/// Returns `Ok(())` on success or a `VkError` when the reference is invalid or
/// authentication is missing. The message is used only when the
/// `unstable-rest-resolve` feature is enabled, and HTTP timeout settings are
/// applied to that flow. On an App-configured host, `--message` is refused
/// because replies must use the dedicated reply identity, not the App.
pub async fn run_resolve(args: ResolveArgs, inputs: RepositoryCommand<'_>) -> Result<(), VkError> {
    let RepositoryCommand {
        global,
        default_repo,
        cli_token,
        env,
    } = inputs;
    let (explicit, number, comment) = parse_pr_thread_reference(&args.reference, default_repo)?;
    let comment_id = comment.ok_or(VkError::InvalidRef)?;
    let repo = resolve_repository(explicit, || discover_repository(None)).await?;
    let identity = CommandIdentity::select(cli_token, global.github_token.as_deref(), env)?;
    let reference = CommentRef {
        repo: &repo,
        pull_number: ResourceNumber::parse(number).ok_or(VkError::InvalidNumber)?,
        comment_id: CommentId::parse(comment_id).ok_or(VkError::InvalidRef)?,
    };
    match identity {
        CommandIdentity::Personal(token) => {
            if token.is_empty() {
                return Err(VkError::MissingAuth);
            }
            #[cfg(feature = "unstable-rest-resolve")]
            {
                let http_timeout =
                    Duration::from_secs(global.http_timeout.unwrap_or(DEFAULT_HTTP_TIMEOUT_SECS));
                let connect_timeout = Duration::from_secs(
                    global
                        .connect_timeout
                        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS),
                );
                resolve::resolve_comment(
                    &token,
                    reference,
                    resolve::ReplyOptions {
                        message: args.message,
                        timeout: http_timeout,
                        connect_timeout,
                    },
                )
                .await
            }
            #[cfg(not(feature = "unstable-rest-resolve"))]
            {
                #[expect(
                    unused_variables,
                    reason = "message is only used with unstable-rest-resolve enabled"
                )]
                let message = args.message;
                resolve::resolve_comment(&token, reference).await
            }
        }
        CommandIdentity::App(host) => {
            if args.message.is_some() {
                return Err(VkError::AppReplyUnsupported);
            }
            let app = AppCommand::new(host, env, global.transcript.as_ref())?;
            let client = app
                .graphql(token_scope(&repo, RESOLVE_COMMAND_PERMISSIONS))
                .await?;
            resolve::resolve_with(&client, reference).await
        }
    }
}
