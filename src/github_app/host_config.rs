//! Trusted host configuration for GitHub App credentials.
//!
//! The GitHub App identity, the private key location, and the API origin
//! decide where an installation token is minted and sent. They therefore
//! live in their own file, outside every worktree, and are never read from
//! project configuration, `[cmds.watch]`, or `VK_CMDS_WATCH_*` variables.
//!
//! The file retains its original `watch-host.toml` name in the user's `vk`
//! configuration directory (`$XDG_CONFIG_HOME/vk`, else `$HOME/.config/vk`)
//! so existing installations keep working. `VK_WATCH_HOST_CONFIG` names
//! another file; that is how tests supply a loopback origin.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ortho_config::EnvSource;
use serde::Deserialize;
use thiserror::Error;

use super::api::ApiOrigin;
use super::budget::Reserves;
use crate::cli_common::duration::parse_duration;

/// Environment variable naming an alternative host configuration file.
const HOST_CONFIG_ENV: &str = "VK_WATCH_HOST_CONFIG";
/// File name of the host configuration.
const HOST_CONFIG_FILE: &str = "watch-host.toml";
/// File name of the default private key, beside the host configuration.
const DEFAULT_KEY_FILE: &str = "github-app.pem";
/// Default lower bound of the polling interval.
const DEFAULT_POLL_MIN: Duration = Duration::from_secs(60);
/// Default upper bound of the polling interval.
const DEFAULT_POLL_MAX: Duration = Duration::from_secs(120);
/// REST calls left unspent in each window unless the file says otherwise.
const DEFAULT_REST_RESERVE: u32 = 1500;
/// GraphQL points left unspent in each window unless the file says
/// otherwise.
const DEFAULT_GRAPHQL_RESERVE: u32 = 1000;

/// Why host configuration could not be used.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub(crate) enum HostConfigError {
    /// Neither `XDG_CONFIG_HOME` nor `HOME` locates a configuration directory.
    #[error("cannot locate the vk configuration directory: set HOME or XDG_CONFIG_HOME")]
    NoConfigDirectory,
    /// The file does not exist.
    #[error(
        "watch host configuration not found at {path}; create it with `app_id = <GitHub App ID>`"
    )]
    Missing {
        /// Where the file was expected.
        path: String,
    },
    /// The file exists but is not valid.
    #[error("watch host configuration at {path} is invalid: {reason}")]
    Invalid {
        /// The file.
        path: String,
        /// What is wrong, without quoting file content.
        reason: &'static str,
    },
}

impl HostConfigError {
    /// Stable machine-readable code.
    pub(crate) const fn code(&self) -> &'static str {
        match self {
            Self::NoConfigDirectory => "no_config_directory",
            Self::Missing { .. } => "host_config_missing",
            Self::Invalid { .. } => "host_config_invalid",
        }
    }
}

/// Validated host settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostConfig {
    /// JWT issuer: the App ID or client ID.
    pub(crate) app_id: String,
    /// Location of the App's private key.
    pub(crate) private_key_path: PathBuf,
    /// Origin every authenticated request targets.
    pub(crate) api_origin: ApiOrigin,
    /// Lower bound of the polling interval.
    pub(crate) poll_min: Duration,
    /// Upper bound of the polling interval.
    pub(crate) poll_max: Duration,
    /// Allowance that App commands never spend.
    pub(crate) reserves: Reserves,
}

/// The App ID as written: a number, or a client ID string.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawAppId {
    /// Numeric App ID.
    Number(u64),
    /// Client ID.
    Text(String),
}

/// The file's keys before validation.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHostConfig {
    /// App ID or client ID.
    app_id: RawAppId,
    /// Private key path; relative paths are anchored at the file's directory.
    private_key_path: Option<PathBuf>,
    /// API origin override.
    api_origin: Option<String>,
    /// Lower bound of the polling interval, such as `60s`.
    poll_interval_min: Option<String>,
    /// Upper bound of the polling interval, such as `120s`.
    poll_interval_max: Option<String>,
    /// REST calls per window that App commands leave unspent.
    rest_reserve: Option<u32>,
    /// GraphQL points per window that App commands leave unspent.
    graphql_reserve: Option<u32>,
}

/// Locate the host configuration file for `env`.
///
/// # Errors
///
/// Returns [`HostConfigError::NoConfigDirectory`] when no variable locates
/// the configuration directory.
pub(crate) fn locate(env: &dyn EnvSource) -> Result<PathBuf, HostConfigError> {
    let non_empty = |key: &str| env.get(key).filter(|value| !value.is_empty());
    if let Some(path) = non_empty(HOST_CONFIG_ENV) {
        return Ok(PathBuf::from(path));
    }
    let absolute = |key| {
        non_empty(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let directory = absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".config")))
        .ok_or(HostConfigError::NoConfigDirectory)?;
    Ok(directory.join("vk").join(HOST_CONFIG_FILE))
}

/// Load and validate the host configuration at `path`.
///
/// # Errors
///
/// Returns a [`HostConfigError`] when the file is missing or invalid.
pub(crate) fn load(path: &Path) -> Result<HostConfig, HostConfigError> {
    let shown = path.display().to_string();
    let invalid = |reason: &'static str| HostConfigError::Invalid {
        path: shown.clone(),
        reason,
    };
    let file = crate::fs_access::open_file(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => HostConfigError::Missing {
            path: shown.clone(),
        },
        _ => invalid("the file could not be opened"),
    })?;
    #[cfg(unix)]
    {
        use cap_std::fs::PermissionsExt;
        let metadata = file
            .metadata()
            .map_err(|_| invalid("cannot check permissions"))?;
        if metadata.permissions().mode() & 0o022 != 0 {
            return Err(invalid(
                "group and other users must not have write permission",
            ));
        }
    }
    // Read only the checked handle, before an `extends` value can open a
    // second file from a worktree or another untrusted location.
    let text =
        crate::fs_access::read_bounded(file).map_err(|_| invalid("cannot read host file"))?;
    let table: toml::Table = toml::from_str(&text).map_err(|_| invalid("invalid TOML"))?;
    if table.contains_key("extends") {
        return Err(invalid("`extends` is not permitted"));
    }
    let raw = table
        .try_into()
        .map_err(|_| invalid("expected `app_id` and only documented keys"))?;
    validate(raw, path).map_err(invalid)
}

/// Load the host configuration when one is configured.
///
/// Returns `Ok(None)` when no configuration directory or default host file
/// exists, so a command can keep its personal-token behaviour on hosts that
/// have not adopted the App. A path named by `VK_WATCH_HOST_CONFIG` that has
/// no file is an error, as is a file that exists but is invalid.
///
/// # Errors
///
/// Returns [`HostConfigError`] when an explicitly named host file is missing
/// or a host file cannot be used.
pub(crate) fn load_optional(env: &dyn EnvSource) -> Result<Option<HostConfig>, HostConfigError> {
    let path = match locate(env) {
        Ok(path) => path,
        Err(HostConfigError::NoConfigDirectory) => return Ok(None),
        Err(error) => return Err(error),
    };
    let has_explicit_path = env
        .get(HOST_CONFIG_ENV)
        .is_some_and(|value| !value.is_empty());
    match load(&path) {
        Ok(config) => Ok(Some(config)),
        Err(HostConfigError::Missing { .. }) if !has_explicit_path => Ok(None),
        Err(error) => Err(error),
    }
}

/// Apply defaults and validate each key.
fn validate(raw: RawHostConfig, path: &Path) -> Result<HostConfig, &'static str> {
    let app_id = match raw.app_id {
        RawAppId::Number(number) => number.to_string(),
        RawAppId::Text(text) => text,
    };
    let is_identifier = !app_id.is_empty()
        && app_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric());
    if !is_identifier {
        return Err("`app_id` must be an App ID or client ID");
    }
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let private_key_path = directory.join(
        raw.private_key_path
            .unwrap_or_else(|| PathBuf::from(DEFAULT_KEY_FILE)),
    );
    let api_origin = raw
        .api_origin
        .as_deref()
        .map_or_else(|| Ok(ApiOrigin::github()), ApiOrigin::parse)
        .map_err(|_| "`api_origin` must be https://api.github.com or an http loopback address")?;
    let interval = |text: Option<String>, default: Duration| {
        text.as_deref()
            .map_or(Ok(default), parse_duration)
            .map_err(|_| "poll intervals must be durations such as 60s")
    };
    let poll_min = interval(raw.poll_interval_min, DEFAULT_POLL_MIN)?;
    let poll_max = interval(raw.poll_interval_max, DEFAULT_POLL_MAX)?;
    if poll_min.is_zero() || poll_min > poll_max {
        return Err("poll_interval_min must be positive and no greater than poll_interval_max");
    }
    Ok(HostConfig {
        app_id,
        private_key_path,
        api_origin,
        poll_min,
        poll_max,
        reserves: Reserves {
            rest: raw.rest_reserve.unwrap_or(DEFAULT_REST_RESERVE),
            graphql: raw.graphql_reserve.unwrap_or(DEFAULT_GRAPHQL_RESERVE),
        },
    })
}

#[cfg(test)]
#[path = "host_config/tests.rs"]
mod tests;
