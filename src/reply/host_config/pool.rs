//! Validate pooled token-file settings before any credential is opened.
//!
//! Pool paths expand only the leading systemd credentials placeholder through
//! the injected environment. Names come from the configured filename and are
//! matched case sensitively. Diagnostics never include paths or supplied names.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use super::{HostError, INVALID, token_path};

/// Largest number of token files accepted in one pool.
pub(super) const MAX_ENTRIES: usize = 64;
/// The only environment placeholder expanded in a pool path.
const CREDENTIALS_PREFIX: &str = "${CREDENTIALS_DIRECTORY}/";

/// One validated token-file location and its selection name.
pub(super) struct Entry {
    /// Expanded absolute path whose contents are read later.
    pub(super) path: PathBuf,
    /// Final filename used to match the CLI selector.
    pub(super) name: String,
}

/// A validated credential source before token bytes are read.
pub(super) enum Source {
    /// Existing singular `github_token_file` setting.
    Single(PathBuf),
    /// An ordered pool with the operator's selected index.
    Pool {
        /// Every pool entry in configuration order.
        entries: Vec<Entry>,
        /// Index chosen by the operator or the sole entry.
        selected: usize,
    },
}

/// Configured credential source and the operator's pool selector.
#[derive(Clone, Copy)]
pub(super) struct Request<'a> {
    /// Singular token-file setting, when configured.
    pub(super) file: Option<&'a str>,
    /// Ordered token-file pool setting, when configured.
    pub(super) files: Option<&'a [String]>,
    /// Operator-supplied pool entry name, when present.
    pub(super) selector: Option<&'a str>,
}

/// Platform directories used to resolve configured credential paths.
#[derive(Clone, Copy)]
pub(super) struct Paths<'a> {
    /// Home directory for `~/` paths.
    pub(super) home: Option<&'a Path>,
    /// Systemd credentials directory for the placeholder.
    pub(super) credentials_directory: Option<&'a Path>,
}

/// Validate the credential keys and choose one file without reading tokens.
pub(super) fn resolve(request: Request<'_>, paths: Paths<'_>) -> Result<Source, HostError> {
    let Request {
        file,
        files,
        selector,
    } = request;
    let Paths {
        home,
        credentials_directory,
    } = paths;
    match (file, files) {
        (Some(text), None) => single(text, selector, home),
        (None, Some(texts)) => pool(texts, selector, home, credentials_directory),
        (Some(_), Some(_)) => Err("conflicting_token_sources".into()),
        (None, None) => Err(INVALID.into()),
    }
}

/// Validate a singular credential path and forbid a pool selector.
fn single(text: &str, selector: Option<&str>, home: Option<&Path>) -> Result<Source, HostError> {
    let path = token_path(text, home).map_err(HostError::from)?;
    if selector.is_some() {
        return Err("unknown_reply_credential".into());
    }
    Ok(Source::Single(path))
}

/// Validate the pool shape and entries, then choose one without reading tokens.
fn pool(
    texts: &[String],
    selector: Option<&str>,
    home: Option<&Path>,
    credentials_directory: Option<&Path>,
) -> Result<Source, HostError> {
    validate_pool_size(texts)?;
    let entries = texts
        .iter()
        .map(|text| entry(text, home, credentials_directory))
        .collect::<Result<Vec<_>, _>>()?;
    reject_duplicate_names(&entries)?;
    let selected = choose(&entries, selector)?;
    Ok(Source::Pool { entries, selected })
}

/// Reject an empty or oversized pool before validating individual paths.
fn validate_pool_size(texts: &[String]) -> Result<(), HostError> {
    if texts.is_empty() {
        return Err("empty_token_pool".into());
    }
    if texts.len() > MAX_ENTRIES {
        return Err(INVALID.into());
    }
    Ok(())
}

/// Validate one configured path and derive its case-sensitive name.
fn entry(
    text: &str,
    home: Option<&Path>,
    credentials_directory: Option<&Path>,
) -> Result<Entry, HostError> {
    let path = pool_path(text, home, credentials_directory)?;
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|name| !name.is_empty())
        .ok_or(INVALID)?
        .to_owned();
    Ok(Entry { path, name })
}

/// Expand only a safe leading systemd credential placeholder for pool paths.
fn pool_path(
    text: &str,
    home: Option<&Path>,
    credentials_directory: Option<&Path>,
) -> Result<PathBuf, HostError> {
    if let Some(rest) = text.strip_prefix(CREDENTIALS_PREFIX) {
        let suffix = credentials_suffix(rest)?;
        let directory = credentials_directory
            .filter(|dir| !dir.as_os_str().is_empty() && dir.is_absolute())
            .ok_or(INVALID)?;
        return Ok(directory.join(suffix));
    }
    if text.starts_with("${") {
        return Err(INVALID.into());
    }
    token_path(text, home).map_err(HostError::from)
}

/// Validate a relative credential suffix, ignoring leading current-directory
/// components while rejecting parent traversal and empty paths.
fn credentials_suffix(rest: &str) -> Result<PathBuf, HostError> {
    if rest.is_empty()
        || rest
            .chars()
            .next_back()
            .is_some_and(std::path::is_separator)
    {
        return Err(INVALID.into());
    }
    let suffix = Path::new(rest);
    if !suffix.is_relative() {
        return Err(INVALID.into());
    }
    let mut normalized = PathBuf::new();
    for component in suffix.components() {
        match component {
            Component::CurDir if normalized.as_os_str().is_empty() => {}
            Component::Normal(part) => normalized.push(part),
            _ => return Err(INVALID.into()),
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(INVALID.into());
    }
    Ok(normalized)
}

/// Reject repeated locations or repeated final filenames before selection.
fn reject_duplicate_names(entries: &[Entry]) -> Result<(), HostError> {
    let mut paths = HashSet::with_capacity(entries.len());
    let mut names = HashSet::with_capacity(entries.len());
    for entry in entries {
        if !paths.insert(entry.path.as_path()) || !names.insert(entry.name.as_str()) {
            return Err("duplicate_token_name".into());
        }
    }
    Ok(())
}

/// Choose one pool entry or report why the selector cannot be satisfied.
fn choose(entries: &[Entry], selector: Option<&str>) -> Result<usize, HostError> {
    match selector {
        None if entries.len() == 1 => Ok(0),
        None => Err("credential_selection_required".into()),
        Some(name) => entries
            .iter()
            .position(|entry| entry.name == name)
            .ok_or_else(|| HostError::from("unknown_reply_credential")),
    }
}
