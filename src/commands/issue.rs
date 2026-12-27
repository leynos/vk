//! Issue display for the `issue` subcommand.

use std::io::Write;

use super::RepositoryCommand;
use termimad::MadSkin;

use super::auth::{AppCommand, CommandIdentity, token_scope};
use super::output::handle_print_result;
use super::{build_graphql_client, warn_on_locale, warn_on_missing_token};
use crate::VkError;
use crate::cli_args::IssueArgs;
use crate::github_app::permissions::ISSUE_COMMAND_PERMISSIONS;
use crate::issues::fetch_issue_with;
use crate::ref_parser::{discover_repository, parse_issue_reference, resolve_repository};

/// Run the `issue` command and print issue details.
///
/// Parameters:
/// - `args`: CLI arguments for selecting an issue reference.
/// - `inputs`: parsed repository, merged options, CLI token and environment.
///
/// Returns `Ok(())` on success or a `VkError` when the reference is invalid or
/// the API request fails.
pub async fn run_issue(args: IssueArgs, inputs: RepositoryCommand<'_>) -> Result<(), VkError> {
    let RepositoryCommand {
        global,
        default_repo,
        cli_token,
        env,
    } = inputs;
    let reference = args.reference.as_deref().ok_or(VkError::InvalidRef)?;
    let (explicit, number) = parse_issue_reference(reference, default_repo)?;
    let number = crate::identifiers::ResourceNumber::parse(number).ok_or(VkError::InvalidNumber)?;
    let repo = resolve_repository(explicit, || discover_repository(None)).await?;
    let identity = CommandIdentity::select(cli_token, global.github_token.as_deref(), env)?;

    let issue = match identity {
        CommandIdentity::Personal(token) => {
            warn_on_missing_token(&token);
            warn_on_locale(env);
            let client = build_graphql_client(&token, global.transcript.as_ref())?;
            fetch_issue_with(&client, &repo, number.get()).await?
        }
        CommandIdentity::App(host) => {
            warn_on_locale(env);
            let app = AppCommand::new(host, env, global.transcript.as_ref())?;
            let client = app
                .graphql(token_scope(&repo, ISSUE_COMMAND_PERMISSIONS))
                .await?;
            fetch_issue_with(&client, &repo, number.get()).await?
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
