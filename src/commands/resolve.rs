//! Review-comment resolution for the `resolve` subcommand.

use ortho_config::EnvSource;

use super::auth::{AppCommand, CommandIdentity, token_scope};
use crate::VkError;
use crate::cli_args::{GlobalArgs, ResolveArgs};
use crate::github_app::permissions::RESOLVE_COMMAND_PERMISSIONS;
use crate::ref_parser::parse_pr_thread_reference;
use crate::resolve::{self, CommentRef, ResolveOptions};

#[cfg(feature = "unstable-rest-resolve")]
use std::time::Duration;

/// Default total HTTP timeout for REST comment resolution, in seconds.
#[cfg(feature = "unstable-rest-resolve")]
const DEFAULT_HTTP_TIMEOUT_SECS: u64 = 10;
/// Default connection timeout for REST comment resolution, in seconds.
#[cfg(feature = "unstable-rest-resolve")]
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 5;

/// Map command transcript and REST settings into resolver options.
pub(super) fn resolve_options(
    global: &GlobalArgs,
    #[cfg(feature = "unstable-rest-resolve")] message: Option<String>,
) -> ResolveOptions<'_> {
    ResolveOptions {
        transcript: global.transcript.as_deref(),
        #[cfg(feature = "unstable-rest-resolve")]
        message,
        #[cfg(feature = "unstable-rest-resolve")]
        timeout: Duration::from_secs(global.http_timeout.unwrap_or(DEFAULT_HTTP_TIMEOUT_SECS)),
        #[cfg(feature = "unstable-rest-resolve")]
        connect_timeout: Duration::from_secs(
            global
                .connect_timeout
                .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS),
        ),
    }
}

/// Run the `resolve` command to resolve a pull request comment.
///
/// Parameters:
/// - `args`: CLI arguments containing the discussion reference and message.
/// - `global`: global CLI options, including repository defaults, transcript
///   output, and timeouts.
/// - `cli_token`: optional authentication token from the CLI.
/// - `env`: injected environment used for identity selection and locale
///   detection.
///
/// Returns `Ok(())` on success or a `VkError` when the reference is invalid or
/// authentication is missing. The message is used only when the
/// `unstable-rest-resolve` feature is enabled, and HTTP timeout settings are
/// applied to that flow. On an App-configured host, any supplied `--message`
/// value is refused before any credential or request because replies must use
/// the dedicated reply identity, not the App.
pub async fn run_resolve(
    args: ResolveArgs,
    global: &GlobalArgs,
    cli_token: Option<&str>,
    env: &dyn EnvSource,
) -> Result<(), VkError> {
    let (repo, number, comment) =
        parse_pr_thread_reference(&args.reference, global.repo.as_deref())?;
    let comment_id = comment.ok_or(VkError::InvalidRef)?;
    let identity = CommandIdentity::select(cli_token, global.github_token.as_deref(), env)?;
    let reference = CommentRef {
        repo: &repo,
        pull_number: number,
        comment_id,
    };
    match identity {
        CommandIdentity::Personal(token) => {
            if !cfg!(feature = "unstable-rest-resolve") && args.message.is_some() {
                return Err(VkError::ReplyUnavailable);
            }
            if token.is_empty() {
                return Err(VkError::MissingAuth);
            }
            let options = resolve_options(
                global,
                #[cfg(feature = "unstable-rest-resolve")]
                args.message,
            );
            let api = resolve::GitHubResolution::connect(&token, &options)?;
            resolve::resolve_comment(&api, reference, &options)
                .await
                .map_err(resolve_failure)
        }
        CommandIdentity::App(host) => {
            if args.message.is_some() {
                return Err(VkError::AppReplyUnsupported);
            }
            let app = AppCommand::new(host, env, global.transcript.as_ref())?;
            let client = app
                .graphql(token_scope(&repo, RESOLVE_COMMAND_PERMISSIONS))
                .await?;
            let options = resolve_options(
                global,
                #[cfg(feature = "unstable-rest-resolve")]
                None,
            );
            let api = resolve::AppResolution::new(&client);
            resolve::resolve_comment(&api, reference, &options)
                .await
                .map_err(resolve_failure)
        }
    }
}

/// Word a resolution failure for the command line.
fn resolve_failure(error: resolve::ResolveError) -> VkError {
    match error {
        resolve::ResolveError::Api(error) => error,
        #[cfg(feature = "unstable-rest-resolve")]
        resolve::ResolveError::ReplyPostedResolutionUnconfirmed(source) => {
            VkError::RequestContext {
                context: concat!(
                    "reply posted but resolution unconfirmed. ",
                    "Check the thread before retrying without --message"
                )
                .into(),
                source,
            }
        }
    }
}
