//! Load layered preferences within the original command budget.

use super::{Cancel, Failure, ReplyArgs};
use crate::{cli_common, config_loader};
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
    load: impl FnOnce(&ReplyArgs) -> Result<ReplyArgs, Failure> + Send + 'static,
) -> Result<(ReplyArgs, ReplyArgs), Failure> {
    let limit = deadline(start, &cli)?;
    let task = tokio::task::spawn_blocking(move || {
        let prefs = load(&cli)?;
        Ok((cli, prefs))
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
