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
    EnvSource, OrthoJsonMergeExt, ScanEnvSource,
    declarative::{LayerComposition, MergeLayer, MergeProvenance},
};
use std::borrow::Cow;
use std::ffi::OsString;
use std::sync::Arc;

mod subcommand;

pub(crate) use subcommand::{load_subcommand_args, selected_config_path};

/// Preserve the selector parsed by clap, including non-Unicode paths.
///
/// `OrthoConfig` takes an argument list. A joined value keeps a leading hyphen
/// in the path from being interpreted as another option.
fn discovery_args(path: Option<&std::path::Path>) -> Vec<OsString> {
    let mut args = vec![OsString::from("vk")];
    if let Some(path) = path {
        let mut option = OsString::from("--config-path=");
        option.push(path);
        args.push(option);
    }
    args
}

/// Merge file and environment layers without an empty CLI flatten group.
pub(crate) fn load_global_args_without_cli_overrides<E>(
    path: Option<&std::path::Path>,
    env: &Arc<E>,
) -> ortho_config::OrthoResult<GlobalArgs>
where
    E: EnvSource + ScanEnvSource + 'static,
{
    let args = discovery_args(path);
    let composition = GlobalArgs::compose_layers_from_iter_with_env(args, Arc::clone(env));
    let (layers, errors) = composition.into_parts();
    let mut filtered_layers = Vec::with_capacity(layers.len() + 1);
    let default_globals = serde_json::to_value(GlobalArgs::default()).into_ortho_merge_json()?;
    filtered_layers.push(MergeLayer::defaults(Cow::Owned(default_globals)));

    for layer in layers {
        if layer.provenance() == MergeProvenance::Cli {
            let value = layer.into_value();
            if value.is_null() {
                continue;
            }
            filtered_layers.push(MergeLayer::cli(Cow::Owned(value)));
        } else {
            filtered_layers.push(layer);
        }
    }

    LayerComposition::new(filtered_layers, errors).into_merge_result(GlobalArgs::merge_from_layers)
}

#[cfg(test)]
mod tests;
