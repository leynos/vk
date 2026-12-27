//! Compose subcommands with the environment chosen at startup.

use crate::{
    Cli, Commands, GlobalArgs, VkError,
    agent_context::write_context,
    commands::{run_issue, run_pr, run_resolve},
    config_loader, exit_unless_success, reply, run_watch, watch,
};
use std::sync::Arc;

/// Reject timeout options on commands without a REST write.
pub(crate) fn reject_timeouts(global: &GlobalArgs) -> Result<(), VkError> {
    if global.http_timeout.is_some() || global.connect_timeout.is_some() {
        Err(VkError::UnsupportedTimeout)
    } else {
        Ok(())
    }
}

/// Load configuration and run the selected sub-command.
pub(crate) async fn dispatch<E: ortho_config::EnvSource + ortho_config::ScanEnvSource + 'static>(
    env: Arc<E>,
    process_arguments: impl IntoIterator<Item = std::ffi::OsString>,
    cli: Cli,
) -> Result<(), VkError> {
    let Cli {
        command,
        global: global_cli,
        config_path,
    } = cli;
    let config_path = config_path.as_deref();
    if matches!(&command, Commands::Context(_) | Commands::Watch(_)) {
        reject_timeouts(&global_cli)?;
    }
    if let Commands::Context(arguments) = &command {
        // Describing the commands needs no configuration, and must work
        // when the configuration is broken.
        return write_context(arguments, &mut std::io::stdout().lock());
    }

    if let Commands::Reply(cli) = command {
        let code = reply::entry::run_reply(cli, global_cli, config_path, env).await;
        exit_unless_success(code);
        return Ok(());
    }
    let cli_token = global_cli.github_token.clone();
    let selected_config = config_loader::selected_config_path(config_path, env.as_ref())?;
    if let Commands::Watch(cli) = command {
        // Answered before the global settings are loaded: they hold the
        // personal token, which a watch must never read.
        let invocation = watch::Invocation {
            cli,
            selected_config: selected_config.as_deref(),
            has_cli_personal_token: cli_token.is_some(),
        };
        return run_watch(&invocation).await;
    }
    let mut global = config_loader::load_global_args_without_cli_overrides_from_process_args(
        process_arguments,
        &env,
    )?;
    global.merge(global_cli);
    if matches!(&command, Commands::Pr(_) | Commands::Issue(_)) {
        reject_timeouts(&global)?;
    }

    match command {
        Commands::Pr(pr_cli) => {
            let args = config_loader::load_subcommand_args(
                &pr_cli,
                selected_config.as_deref(),
                Arc::clone(&env),
            )?;
            run_pr(args, &global, cli_token.as_deref(), env.as_ref()).await
        }
        Commands::Issue(issue_cli) => {
            let args = config_loader::load_subcommand_args(
                &issue_cli,
                selected_config.as_deref(),
                Arc::clone(&env),
            )?;
            run_issue(args, &global, cli_token.as_deref(), env.as_ref()).await
        }
        Commands::Resolve(resolve_cli) => {
            let args = config_loader::load_subcommand_args(
                &resolve_cli,
                selected_config.as_deref(),
                Arc::clone(&env),
            )?;
            run_resolve(args, &global, cli_token.as_deref(), env.as_ref()).await
        }
        // Answered above, before the global settings are loaded.
        Commands::Watch(_) | Commands::Reply(_) => Ok(()),
        // Answered above, before any configuration is read.
        Commands::Context(arguments) => write_context(&arguments, &mut std::io::stdout().lock()),
    }
}
