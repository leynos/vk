//! Helpers for loading global configuration without subcommand CLI overrides.
//!
//! The binary parses full CLI input, but the global configuration flatten group
//! must be merged separately so subcommand tokens do not interfere with config
//! discovery. This module preserves generated discovery flags such as
//! `--config-path` while filtering the empty CLI layer that would otherwise
//! flatten grouped global values to `null`.
//!
//! `ortho_config` v0.12.0 treats every non-empty explicit selector as a
//! required candidate. A missing, unreadable, malformed, or unanchorable
//! `--config-path` or `VK_CONFIG_PATH` value therefore fails the load even when
//! an automatic candidate exists. Selector validation belongs to discovery;
//! this adapter deliberately reads the selected file only once.

use crate::cli_args::GlobalArgs;
use ortho_config::{
    EnvSource, OrthoJsonMergeExt, ProcessEnv, ScanEnvSource,
    declarative::{LayerComposition, MergeLayer, MergeProvenance},
};
use std::borrow::Cow;
use std::ffi::OsString;
use std::sync::Arc;

mod subcommand;

pub(crate) use subcommand::{load_subcommand_args, selected_config_path};

/// Load global configuration layers without letting an empty CLI flatten group
/// overwrite file or environment values.
pub(crate) fn load_global_args_without_cli_overrides() -> ortho_config::OrthoResult<GlobalArgs> {
    load_global_args_without_cli_overrides_from_process_args(
        std::env::args_os(),
        &Arc::new(ProcessEnv),
    )
}

/// Preserve generated discovery overrides from the process argv while
/// excluding subcommand tokens that `GlobalArgs` cannot parse on its own.
fn load_global_args_without_cli_overrides_from_process_args<I, T, E>(
    args: I,
    env: &Arc<E>,
) -> ortho_config::OrthoResult<GlobalArgs>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
    E: EnvSource + ScanEnvSource + 'static,
{
    load_global_args_without_cli_overrides_from_iter(global_discovery_args_from_iter(args), env)
}

/// Compose and merge global configuration layers while filtering out an empty
/// CLI layer that would otherwise flatten grouped values to `null`.
fn load_global_args_without_cli_overrides_from_iter<I, T, E>(
    args: I,
    env: &Arc<E>,
) -> ortho_config::OrthoResult<GlobalArgs>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
    E: EnvSource + ScanEnvSource + 'static,
{
    let composition = GlobalArgs::compose_layers_from_iter_with_env(args, Arc::clone(env));
    let (layers, errors) = composition.into_parts();
    let mut filtered_layers = Vec::with_capacity(layers.len() + 1);
    let default_globals = serde_json::to_value(GlobalArgs::default()).into_ortho_merge_json()?;
    filtered_layers.push(MergeLayer::defaults(Cow::Owned(default_globals)));

    filtered_layers.extend(layers.into_iter().filter_map(|layer| {
        match layer.provenance() {
            MergeProvenance::Cli if layer.value().is_null() => None,
            MergeProvenance::File | MergeProvenance::Profile => Some(repository_layer(layer)),
            MergeProvenance::Environment => {
                let mut value = layer.into_value();
                // Preserve text such as "true" for repository validation.
                let raw = env
                    .get("VK_REPO")
                    .map(|raw| raw.to_string_lossy().into_owned());
                if let (Some(repo), Some(raw)) = (value.get_mut("repo"), raw) {
                    *repo = serde_json::Value::String(raw.trim().to_owned());
                }
                Some(MergeLayer::environment(Cow::Owned(value)))
            }
            _ => Some(layer),
        }
    }));

    LayerComposition::new(filtered_layers, errors).into_merge_result(GlobalArgs::merge_from_layers)
}

/// Keep a non-string repository present but invalid until CLI precedence is known.
///
/// For example, `repo = true` must fail as a repository usage error unless
/// overridden. The empty string cannot identify a repository and avoids
/// copying arbitrary configuration data into a diagnostic.
fn repository_layer(layer: MergeLayer<'_>) -> MergeLayer<'_> {
    let profile = layer.provenance() == MergeProvenance::Profile;
    let path = layer.path().map(ToOwned::to_owned);
    let mut value = layer.into_value();
    if let Some(repo) = value.get_mut("repo").filter(|repo| !repo.is_string()) {
        *repo = serde_json::Value::String(String::new());
    }
    if profile {
        MergeLayer::profile(Cow::Owned(value), path)
    } else {
        MergeLayer::file(Cow::Owned(value), path)
    }
}

/// Extract generated `--config-path` discovery overrides from full process argv
/// so the global loader can honour explicit config-file selection without
/// trying to parse subcommand tokens.
fn global_discovery_args_from_iter<I, T>(args: I) -> Vec<OsString>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let terminator = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let (before_terminator, _) = args.split_at(terminator);
    let mut args = before_terminator.iter().cloned();
    let mut filtered = vec![args.next().unwrap_or_else(|| OsString::from("vk"))];

    // `--` ends option parsing: everything after it is a literal positional
    // argument, including a file filter that spells `--config-path=...`.
    while let Some(arg) = args.next() {
        append_discovery_argument(arg, &mut args, &mut filtered);
    }

    filtered
}

/// Append `arg` when it is a discovery selector, consuming its value if it is
/// the separate `--config-path <PATH>` spelling.
fn append_discovery_argument<I>(arg: OsString, rest: &mut I, filtered: &mut Vec<OsString>)
where
    I: Iterator<Item = OsString>,
{
    if arg == "--config-path" {
        filtered.push(arg);
        filtered.extend(rest.next());
        return;
    }

    // Compare encoded bytes so a joined selector survives a path that is not
    // valid Unicode; converting the whole argument to `str` would drop it.
    let is_joined_selector = arg.as_encoded_bytes().starts_with(b"--config-path=");
    if is_joined_selector {
        filtered.push(arg);
    }
}

#[cfg(test)]
mod tests;
