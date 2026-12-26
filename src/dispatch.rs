//! Compose subcommands with the environment chosen at startup.

use crate::{
    Commands, GlobalArgs, VkError,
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
    command: Commands,
    global_cli: GlobalArgs,
    config_path: Option<&std::path::Path>,
) -> Result<(), VkError> {
    // Loading global settings may read a personal token. Defer this work
    // until a command requiring a personal token has been selected.
    let personal = |options: GlobalArgs| -> Result<_, VkError> {
        let cli_token = options.github_token.clone();
        let selected = config_loader::selected_config_path(config_path, env.as_ref())?;
        let mut global = config_loader::load_global_args_without_cli_overrides_from_process_args(
            process_arguments,
            &env,
        )?;
        global.merge(options);
        Ok((cli_token, selected, global))
    };
    match command {
        Commands::Context(arguments) => {
            reject_timeouts(&global_cli)?;
            write_context(&arguments, &mut std::io::stdout().lock())
        }
        Commands::Reply(cli) => {
            let code = reply::entry::run_reply(cli, global_cli, config_path, env).await;
            exit_unless_success(code);
            Ok(())
        }
        Commands::Watch(cli) => {
            reject_timeouts(&global_cli)?;
            let selected = config_loader::selected_config_path(config_path, env.as_ref())?;
            run_watch(&watch::Invocation {
                cli,
                selected_config: selected.as_deref(),
                has_cli_personal_token: global_cli.github_token.is_some(),
            })
            .await
        }
        Commands::Pr(cli) => {
            let (token, selected, global) = personal(global_cli)?;
            reject_timeouts(&global)?;
            let args =
                config_loader::load_subcommand_args(&cli, selected.as_deref(), Arc::clone(&env))?;
            run_pr(args, &global, token.as_deref(), env.as_ref()).await
        }
        Commands::Issue(cli) => {
            let (token, selected, global) = personal(global_cli)?;
            reject_timeouts(&global)?;
            let args =
                config_loader::load_subcommand_args(&cli, selected.as_deref(), Arc::clone(&env))?;
            run_issue(args, &global, token.as_deref(), env.as_ref()).await
        }
        Commands::Resolve(cli) => {
            let (token, selected, global) = personal(global_cli)?;
            let args =
                config_loader::load_subcommand_args(&cli, selected.as_deref(), Arc::clone(&env))?;
            run_resolve(args, &global, token.as_deref(), env.as_ref()).await
        }
    }
}
