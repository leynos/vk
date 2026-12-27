//! Load one dedicated reply identity from private host files.
//!
//! The default host file alone determines the credential source and its
//! destination. The selected project configuration and environment overrides
//! for normal command options have no authority over either value.

mod gh;
pub(super) use gh::lookup;
mod lifecycle;
mod pool;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use ortho_config::EnvSource;
use serde::Deserialize;
use tokio::time::{Instant, timeout_at};
use tracing::Instrument;
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::fs_access::PrivateFileError;

/// Read only permission-checked, bounded files selected by the host adapter.
pub(super) type Reader = fn(&Path) -> Result<Zeroizing<String>, PrivateFileError>;

/// A safe diagnostic that never retains a path, token or underlying error.
#[derive(Debug)]
pub(super) struct HostError {
    /// Stable machine-readable diagnosis.
    pub(super) code: &'static str,
    /// Actual Unix permission bits, only for permissions failures.
    pub(super) mode: Option<u32>,
}

impl From<&'static str> for HostError {
    fn from(code: &'static str) -> Self {
        Self { code, mode: None }
    }
}

/// One validated credential and the independent identity it must never match.
pub(super) struct Credentials {
    /// Bearer value, cleared on drop.
    pub(super) token: Zeroizing<String>,
    /// Confirmed login of the account responsible for the pull request.
    pub(super) lifecycle: String,
    /// Absolute API origin without trailing slash.
    pub(super) origin: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Credentials")
            .finish_non_exhaustive()
    }
}

/// The host file can also hold unrelated configuration for other commands.
#[derive(Deserialize)]
struct Document {
    /// Only the dedicated reply table belongs to this adapter.
    reply: Settings,
}

/// Unknown fields here might indicate a misspelt trust setting.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Path to the singular credential permitted to post.
    github_token_file: Option<String>,
    /// Ordered pool of credential files permitted to post.
    github_token_files: Option<Vec<String>>,
    /// Explicit operator-supplied account to exclude.
    lifecycle_login: Option<String>,
    /// Permission to consult the OS user's GitHub CLI account.
    #[serde(default)]
    trust_gh_lifecycle_account: bool,
    /// Trusted service origin, including loopback for integration tests.
    api_origin: Option<String>,
}

/// Host settings needed after leaving the blocking file reader.
pub(super) struct Pending {
    /// Only the fields needed for establishing trust remain.
    settings: Settings,
    /// Validated token awaiting preflight.
    token: Zeroizing<String>,
    /// Normalized destination.
    origin: String,
}

/// Checked default-config path and directories used to resolve credentials.
struct HostPaths<'a> {
    /// Default host configuration file.
    config: &'a Path,
    /// Home directory for `~/` credential paths.
    home: Option<&'a Path>,
    /// Systemd credentials directory for pool placeholders.
    credentials_directory: Option<&'a Path>,
}

/// Report corrupt settings without identifying a file or disclosing its bytes.
const INVALID: &str = "invalid_configuration";

/// Load the host credential before the first API request.
///
/// For example, `load(&env, deadline, None, reader).await` rejects a missing
/// configuration with `invalid_configuration`, even if `GITHUB_TOKEN` is set.
pub(super) async fn load(
    env: &impl EnvSource,
    deadline: Instant,
    selector: Option<&str>,
    reader: impl Fn(&Path) -> Result<Zeroizing<String>, PrivateFileError> + Send + 'static,
) -> Result<Pending, HostError> {
    let home = env.get("HOME").filter(|v| !v.is_empty()).map(PathBuf::from);
    let directory = env
        .get("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|path| path.join(".config")))
        .filter(|path| path.is_absolute())
        .ok_or(INVALID)?;
    let credentials_directory = env
        .get("CREDENTIALS_DIRECTORY")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let owned_selector = selector.map(str::to_owned);
    let config = directory.join("vk/config.toml");
    timeout_at(
        deadline,
        tokio::task::spawn_blocking(move || {
            let paths = HostPaths {
                config: &config,
                home: home.as_deref(),
                credentials_directory: credentials_directory.as_deref(),
            };
            read_host(&paths, owned_selector.as_deref(), reader)
        }),
    )
    .instrument(tracing::info_span!("credential_read"))
    .await
    .map_err(|_| "timeout")?
    .map_err(|_| INVALID)?
}

impl Pending {
    /// Establish the exclusion identity separately from reading host files.
    /// For example, an explicit login leaves the lookup unused.
    pub(super) async fn resolve(
        self,
        lookup: impl AsyncFnOnce() -> Result<String, &'static str>,
    ) -> Result<Credentials, HostError> {
        let lifecycle = lifecycle::resolve(
            self.settings.lifecycle_login,
            self.settings.trust_gh_lifecycle_account,
            lookup,
        )
        .instrument(tracing::info_span!("lifecycle_identity"))
        .await?;
        Ok(Credentials {
            token: self.token,
            lifecycle,
            origin: self.origin,
        })
    }
}

/// Parse only the bytes whose permissions and size were checked on the handle.
fn read_host(
    paths: &HostPaths<'_>,
    selector: Option<&str>,
    reader: impl Fn(&Path) -> Result<Zeroizing<String>, PrivateFileError>,
) -> Result<Pending, HostError> {
    let contents = read_configuration(paths.config, &reader)?;
    let Document { reply: settings } = toml::from_str(contents.as_str()).map_err(|_| INVALID)?;
    let origin = validate_origin(
        settings
            .api_origin
            .as_deref()
            .unwrap_or("https://api.github.com"),
    )?;
    let source = pool::resolve(
        pool::Request {
            file: settings.github_token_file.as_deref(),
            files: settings.github_token_files.as_deref(),
            selector,
        },
        pool::Paths {
            home: paths.home,
            credentials_directory: paths.credentials_directory,
        },
    )?;
    let token = match source {
        pool::Source::Single(path) => read_token(&path, &reader)?,
        pool::Source::Pool { entries, selected } => read_pool_token(&entries, selected, &reader)?,
    };
    Ok(Pending {
        settings,
        token,
        origin,
    })
}

/// Read the host configuration through the checked private-file boundary.
fn read_configuration(
    path: &Path,
    reader: &impl Fn(&Path) -> Result<Zeroizing<String>, PrivateFileError>,
) -> Result<Zeroizing<String>, HostError> {
    reader(path).map_err(|error| match error {
        PrivateFileError::TooPermissive { mode } => HostError {
            code: "config_too_permissive",
            mode: Some(mode),
        },
        PrivateFileError::Io(_) => INVALID.into(),
    })
}

/// Read and validate one token file through the checked private-file boundary.
fn read_token(
    path: &Path,
    reader: &impl Fn(&Path) -> Result<Zeroizing<String>, PrivateFileError>,
) -> Result<Zeroizing<String>, HostError> {
    let raw = reader(path).map_err(|error| match error {
        PrivateFileError::TooPermissive { mode } => HostError {
            code: "token_file_too_permissive",
            mode: Some(mode),
        },
        PrivateFileError::Io(io) if io.kind() == ErrorKind::InvalidData => {
            "token_file_invalid".into()
        }
        PrivateFileError::Io(_) => "token_file_unreadable".into(),
    })?;
    let token = validate_token(raw.as_str())?;
    Ok(Zeroizing::new(token.to_owned()))
}

/// Validate every pool member, reject duplicates and retain only the selection.
fn read_pool_token(
    entries: &[pool::Entry],
    selected: usize,
    reader: &impl Fn(&Path) -> Result<Zeroizing<String>, PrivateFileError>,
) -> Result<Zeroizing<String>, HostError> {
    let mut tokens = Vec::with_capacity(entries.len());
    for entry in entries {
        tokens.push(read_token(&entry.path, reader)?);
    }
    reject_duplicate_values(&tokens)?;
    Ok(tokens.into_iter().nth(selected).ok_or(INVALID)?)
}

/// Reject equal trimmed token values without retaining or reporting them.
fn reject_duplicate_values(tokens: &[Zeroizing<String>]) -> Result<(), HostError> {
    let mut seen = HashSet::with_capacity(tokens.len());
    for token in tokens {
        if !seen.insert(token.as_str()) {
            return Err("duplicate_token_value".into());
        }
    }
    Ok(())
}

impl fmt::Debug for Pending {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Pending").finish_non_exhaustive()
    }
}

/// Reject working-directory-relative paths even when HOME is relative.
fn token_path(text: &str, home: Option<&Path>) -> Result<PathBuf, &'static str> {
    let path = match text.strip_prefix("~/") {
        Some(rest) if !rest.is_empty() && Path::new(rest).is_relative() => {
            home.ok_or(INVALID)?.join(rest)
        }
        _ => PathBuf::from(text),
    };
    path.is_absolute().then_some(path).ok_or(INVALID)
}

/// One printable ASCII record with optional surrounding whitespace.
fn validate_token(text: &str) -> Result<&str, &'static str> {
    let record = text.trim();
    if record.is_empty() {
        return Err("token_file_empty");
    }
    if record.len() > 255 || !record.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("token_file_invalid");
    }
    Ok(record)
}

/// Reduce the configured URL to a bare origin before any credential is attached.
fn validate_origin(text: &str) -> Result<String, &'static str> {
    let url = Url::parse(text).map_err(|_| INVALID)?;
    let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    let allowed = url.scheme() == "https" || (url.scheme() == "http" && loopback);
    let origin = url.origin().ascii_serialization();
    if !allowed || url.as_str() != format!("{origin}/") {
        return Err(INVALID);
    }
    Ok(origin)
}
