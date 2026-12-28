//! Subcommand configuration helpers for integration tests.
//!
//! Defines utilities that wrap CLI argument builders and merge logic so tests
//! can exercise configuration, environment, and CLI precedence.

use crate::env_support::MergeEnv;
use ortho_config::SubcmdConfigMerge;

/// Merge CLI arguments against config and environment sources for tests.
///
/// Arguments:
/// - `config`: TOML written to a temporary config file referenced by `VK_CONFIG_PATH`.
/// - `env`: environment variable pairs injected into the merge; `Some` sets a value and `None` leaves it unset.
/// - `cli`: CLI arguments providing highest-precedence overrides.
///
/// The injected working directory is the config directory, so discovery finds the
/// generated `.vk.toml` and never the process's working directory.
///
/// # Examples
/// `test_pr_load_and_merge_precedence` in `tests/subcommand_merge.rs`
/// exercises this helper with CLI, environment and file values and verifies
/// which `pr` reference wins in each case.
pub fn merge_with_sources<T>(config: &str, env: &[(&str, Option<&str>)], cli: &T) -> T
where
    T: SubcmdConfigMerge
        + ortho_config::OrthoConfig
        + ortho_config::RequiredConfigSchema
        + serde::Serialize,
    T: Default,
{
    let merge_env = MergeEnv::new(config, env);

    let context = format!("merge {} args", std::any::type_name::<T>());
    cli.load_and_merge_with_env(merge_env.env())
        .expect(&context)
}
