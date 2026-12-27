//! Compose subcommands with the environment chosen at startup.

use crate::{
    Cli, Commands, GlobalArgs, VkError,
    agent_context::write_context,
    commands::{run_issue, run_pr, run_resolve},
    config_loader, exit_unless_success, reply, watch,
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
pub(crate) async fn dispatch<
    E: ortho_config::EnvSource + ortho_config::ScanEnvSource + Clone + 'static,
>(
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
            let invocation = watch::Invocation {
                cli,
                selected_config: selected.as_deref(),
                has_cli_personal_token: global_cli.github_token.is_some(),
            };
            run_watch(&invocation, env.as_ref()).await;
            Ok(())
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

/// Observe on the process streams, then apply the watch exit status.
async fn run_watch<E: ortho_config::EnvSource + ortho_config::ScanEnvSource + Clone + 'static>(
    invocation: &watch::Invocation<'_>,
    env: &E,
) {
    // Do not lock streams across the observation: other threads may log.
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    let mut streams = watch::Streams {
        is_stdout_terminal: std::io::IsTerminal::is_terminal(&stdout),
        stdout: &mut stdout,
        stderr: &mut stderr,
    };
    let exit_code = observe_watch(invocation, env, &mut streams).await;
    exit_unless_success(exit_code);
}

/// Keep the environment selected by dispatch through watch composition.
async fn observe_watch<
    E: ortho_config::EnvSource + ortho_config::ScanEnvSource + Clone + 'static,
>(
    invocation: &watch::Invocation<'_>,
    env: &E,
    streams: &mut watch::Streams<'_>,
) -> u8 {
    watch::run(invocation, env, streams).await
}

#[cfg(test)]
mod tests {
    //! Verify watch composition uses the environment supplied at dispatch.

    use clap::Parser as _;
    use ortho_config::MapEnv;

    use super::observe_watch;
    use crate::{Cli, Commands, watch};

    #[tokio::test]
    async fn watch_uses_injected_host_config_location() {
        let cli = Cli::try_parse_from(["vk", "watch", "https://github.com/o/r/pull/1", "--json"])
            .expect("watch arguments should parse");
        let Commands::Watch(cli) = cli.command else {
            panic!("parsed command should be watch");
        };
        let host_path = "/injected/watch-host-config-does-not-exist.toml";
        let env = MapEnv::new().with_var("VK_WATCH_HOST_CONFIG", host_path);
        let invocation = watch::Invocation {
            cli,
            selected_config: None,
            has_cli_personal_token: false,
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut streams = watch::Streams {
            stdout: &mut stdout,
            stderr: &mut stderr,
            is_stdout_terminal: false,
        };

        let exit_code = observe_watch(&invocation, &env, &mut streams).await;
        let diagnostic: serde_json::Value =
            serde_json::from_slice(&stderr).expect("watch diagnostic should be JSON");
        assert_eq!(
            exit_code, 2,
            "missing injected host config is a usage error"
        );
        assert_eq!(
            diagnostic.get("code").and_then(serde_json::Value::as_str),
            Some("host_config_missing"),
            "watch should reach the injected host config location"
        );
        assert!(
            diagnostic.to_string().contains(host_path),
            "diagnostic should name the injected host config location"
        );
        assert!(stdout.is_empty(), "failed watch should not write stdout");
    }
}
