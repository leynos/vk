//! Issue display for the `issue` subcommand.

use std::io::Write;

use ortho_config::EnvSource;
use termimad::MadSkin;

use super::auth::{AppCommand, CommandIdentity, token_scope};
use super::output::handle_print_result;
use super::{build_graphql_client, warn_on_locale, warn_on_missing_token};
use crate::VkError;
use crate::cli_args::{GlobalArgs, IssueArgs};
use crate::github_app::permissions::ISSUE_COMMAND_PERMISSIONS;
use crate::issues::fetch_issue_with;
use crate::ref_parser::parse_issue_reference;

/// Run the `issue` command and print issue details.
///
/// Parameters:
/// - `args`: CLI arguments for selecting an issue reference.
/// - `global`: global CLI options, including repository defaults and transcript
///   output.
/// - `cli_token`: optional authentication token from the CLI.
/// - `env`: injected environment used for identity selection and locale
///   detection.
///
/// Returns `Ok(())` on success or a `VkError` when the reference is invalid or
/// the API request fails.
pub async fn run_issue(
    args: IssueArgs,
    global: &GlobalArgs,
    cli_token: Option<&str>,
    env: &dyn EnvSource,
) -> Result<(), VkError> {
    let reference = args.reference.as_deref().ok_or(VkError::InvalidRef)?;
    let (repo, number) = parse_issue_reference(reference, global.repo.as_deref())?;
    let identity = CommandIdentity::select(cli_token, global.github_token.as_deref(), env)?;

    let issue = match identity {
        CommandIdentity::Personal(token) => {
            warn_on_missing_token(&token);
            warn_on_locale(env);
            let client = build_graphql_client(&token, global.transcript.as_deref())?;
            fetch_issue_with(&client, &repo, number).await?
        }
        CommandIdentity::App(host) => {
            warn_on_locale(env);
            let app = AppCommand::new(host, env, global.transcript.as_ref())?;
            let client = app
                .graphql(token_scope(&repo, ISSUE_COMMAND_PERMISSIONS))
                .await?;
            fetch_issue_with(&client, &repo, number).await?
        }
    };

    let skin = MadSkin::default();
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    if handle_print_result(
        skin.write_text_on(&mut handle, &format!("**{}**", issue.title)),
        "issue title",
    ) {
        return Ok(());
    }
    if handle_print_result(skin.write_text_on(&mut handle, &issue.body), "issue body") {
        return Ok(());
    }
    if handle_print_result(writeln!(handle), "issue footer") {
        return Ok(());
    }
    Ok(())
}
