//! Load layered preferences within the original command budget.

use super::{Cancel, Failure, GlobalArgs, ReplyArgs};
use crate::{cli_common, config_loader};
use ortho_config::OrthoConfig as _;
use std::{path::Path, time::Duration};
use tokio::time::Instant;

/// Both the provisional startup budget and the merged deadline use the same
/// start time, so preference loading never resets the invocation clock.
pub(super) fn deadline(start: Instant, options: &ReplyArgs) -> Result<Instant, Failure> {
    let duration = cli_common::duration::parse_timeout(options.timeout.as_deref().unwrap_or("60s"))
        .ok()
        .filter(|duration| *duration <= Duration::from_mins(10))
        .ok_or_else(|| Failure::usage("invalid_timeout"))?;
    Ok(start + duration)
}

/// Only the CLI or the default can bound the initial read. The worker owns
/// its inputs and performs no writes if the caller exits during a stalled read.
pub(super) async fn load_preferences(
    cli: ReplyArgs,
    start: Instant,
    cancel: &Cancel,
    load: impl FnOnce(&ReplyArgs) -> Result<(ReplyArgs, GlobalArgs), Failure> + Send + 'static,
) -> Result<(ReplyArgs, ReplyArgs, GlobalArgs), Failure> {
    let limit = deadline(start, &cli)?;
    let task = tokio::task::spawn_blocking(move || {
        let (prefs, global) = load(&cli)?;
        Ok((cli, prefs, global))
    });
    tokio::select! {
        biased;
        () = cancel.clone() => Err(Failure::new("interrupted", "interrupted")),
        () = tokio::time::sleep_until(limit) => Err(Failure::new("timeout", "timeout")),
        result = task => result.map_err(|_| Failure::new("failed", "input_unavailable"))?,
    }
}

/// Merge only ordinary preferences. The validated source and target always come from argv.
pub(super) fn preferences<E: ortho_config::EnvSource + ortho_config::ScanEnvSource + 'static>(
    cli: &ReplyArgs,
    path: Option<&Path>,
    env: std::sync::Arc<E>,
) -> Result<ReplyArgs, Failure> {
    let selected = config_loader::selected_config_path(path, env.as_ref())
        .map_err(|_| Failure::usage("invalid_configuration"))?;
    config_loader::load_subcommand_args(cli, selected.as_deref(), env)
        .map_err(|_| Failure::usage("invalid_configuration"))
}

/// Only request deadlines may cross from global settings into reply.
/// Loading `GlobalArgs` here would also deserialize personal credentials.
#[derive(
    clap::Parser, serde::Deserialize, serde::Serialize, ortho_config::OrthoConfig, Default, Debug,
)]
#[ortho_config(prefix = "VK")]
struct RequestTimeouts {
    /// Per-request deadline in seconds.
    #[arg(long)]
    http_timeout: Option<u64>,
    /// Connection deadline in seconds.
    #[arg(long)]
    connect_timeout: Option<u64>,
}

/// Apply lower-priority deadline settings without importing any credentials.
pub(super) fn request_timeouts<
    E: ortho_config::EnvSource + ortho_config::ScanEnvSource + 'static,
>(
    mut global: GlobalArgs,
    path: Option<&Path>,
    env: std::sync::Arc<E>,
) -> Result<GlobalArgs, Failure> {
    let mut arguments = vec![std::ffi::OsString::from("vk")];
    if let Some(path) = path {
        arguments.push("--config-path".into());
        arguments.push(path.as_os_str().to_owned());
    }
    let configured = RequestTimeouts::load_from_iter_with_env(arguments, env)
        .map_err(|_| Failure::usage("invalid_configuration"))?;
    global.http_timeout = global.http_timeout.or(configured.http_timeout);
    global.connect_timeout = global.connect_timeout.or(configured.connect_timeout);
    Ok(global)
}
