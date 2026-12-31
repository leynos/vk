//! Capability-based access to files named by the user or reported by Git.
//!
//! The command line accepts a transcript path and Git reports where
//! `FETCH_HEAD` lives, so neither path is known to be beneath a directory this
//! program already holds. `create_file`, `read_to_string`, and
//! `read_private_file` open the path's parent directory as a [`Dir`] and act on
//! the file name beneath it, so file access goes through a directory capability
//! rather than `std::fs`; `open_owned_dir` instead creates the supplied
//! directory and opens it directly. This is the main production caller of
//! `ambient_authority`, with one exception: `LedgerStore::peek` in
//! `watch/budget/store.rs` opens the ledger directory directly so a reader
//! without the lock sees one complete ledger. Integration-test helpers in
//! `tests/support/capfs.rs` and the quota tests call it too. The helpers do not
//! confine a path to a preselected root: each acquires authority over whichever
//! parent it is given.
//!
//! One behaviour differs from `std::fs`: `cap-std` resolves symlinks within the
//! opened directory and refuses one whose target escapes it, including an
//! absolute target. A transcript path or `FETCH_HEAD` that is itself such a
//! symlink now fails, and the callers treat that as they treat any I/O error.
//! The restriction is intentional.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, File};
use zeroize::{Zeroize, Zeroizing};

/// Locate the trusted vk configuration directory without consulting the checkout.
///
/// For example, a relative XDG value falls back to an absolute home directory.
pub(crate) fn host_config_dir(env: &dyn ortho_config::EnvSource) -> Option<PathBuf> {
    let absolute = |key| {
        env.get(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".config")))
        .map(|directory| directory.join("vk"))
}

/// Split `path` into the directory that holds it and the file name.
fn parent_and_name(path: &Path) -> io::Result<(&Path, &std::ffi::OsStr)> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} does not name a file", path.display()),
        )
    })?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok((parent, name))
}

/// Open the directory that holds `path` as a capability.
fn open_parent(parent: &Path) -> io::Result<Dir> {
    Dir::open_ambient_dir(parent, ambient_authority())
}

/// Create `path` and any missing parents, and open it as a directory.
///
/// For a directory this program owns outright, such as its state directory:
/// the caller then reaches every file through the returned capability.
///
/// # Errors
///
/// Returns the I/O error when the directory cannot be created or opened.
///
/// # Examples
///
/// ```ignore
/// let state = open_owned_dir(Path::new("/home/me/.local/state/vk"))?;
/// let ledger = state.open("watch-ledger.json")?;
/// ```
pub(crate) fn open_owned_dir(path: &Path) -> io::Result<Dir> {
    Dir::create_ambient_dir_all(path, ambient_authority())?;
    Dir::open_ambient_dir(path, ambient_authority())
}

/// Create (or truncate) the file at `path` for writing.
///
/// # Errors
///
/// Returns the I/O error when the parent directory cannot be opened or the file
/// cannot be created.
pub(crate) fn create_file(path: &Path) -> io::Result<File> {
    let (parent, name) = parent_and_name(path)?;
    open_parent(parent)?.create(name)
}

/// Read the whole file at `path` into a string.
///
/// # Errors
///
/// Returns the I/O error when the parent directory or the file cannot be
/// opened, or when the contents are not valid UTF-8.
pub(crate) fn read_to_string(path: &Path) -> io::Result<String> {
    let (parent, name) = parent_and_name(path)?;
    let mut contents = String::new();
    open_parent(parent)?
        .open(name)?
        .read_to_string(&mut contents)?;
    Ok(contents)
}

/// Largest private file read into memory; a PEM-encoded key is a few KiB.
const MAX_PRIVATE_FILE_BYTES: u64 = 64 * 1024;

/// Why a private file was not read.
#[derive(Debug)]
pub(crate) enum PrivateFileError {
    /// The file could not be opened or read, or is implausibly large.
    Io(io::Error),
    /// Users other than the owner can read or write the file.
    TooPermissive {
        /// Permission bits found on the file.
        mode: u32,
    },
}

impl From<io::Error> for PrivateFileError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Open an existing regular file relative to its parent capability.
///
/// For example, a caller can bound a body with `open_file(path)?.take(60_001)`.
/// Returns an I/O error for a non-regular file or a failed open.
pub(crate) fn open_file(path: &Path) -> io::Result<File> {
    let (parent, name) = parent_and_name(path)?;
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        // A FIFO would otherwise wait for a writer before the metadata check.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = open_parent(parent)?.open_with(name, &options)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    Ok(file)
}

/// Read a secret file, refusing one that other users can reach.
///
/// The check is made on the open handle, so the file that is read is the file
/// that was checked. On platforms without Unix permission bits the check is
/// skipped. Bytes are read directly into a preallocated backing buffer that is
/// zeroized on every exit path, including a failed UTF-8 read or a file that
/// grows past the limit; the final string is zeroized as well.
///
/// # Errors
///
/// Returns [`PrivateFileError::TooPermissive`] when any group or other
/// permission bit is set, and [`PrivateFileError::Io`] for I/O failures,
/// invalid UTF-8, or a file larger than 64 KiB.
pub(crate) fn read_private_file(path: &Path) -> Result<Zeroizing<String>, PrivateFileError> {
    let file = open_file(path)?;
    let metadata = file.metadata()?;
    if let Some(mode) = shared_access_mode(&metadata) {
        return Err(PrivateFileError::TooPermissive { mode });
    }
    if metadata.len() > MAX_PRIVATE_FILE_BYTES {
        return Err(too_large());
    }
    read_bounded(file)
}

/// Read at most one byte past the private-file limit into zeroizing storage.
///
/// Reading through a preallocated slice avoids the stack scratch buffer and
/// reallocations that `read_to_string` can leave behind. The limit is checked
/// after the read so a file that grows after the metadata check is still
/// rejected.
pub(super) fn read_bounded(reader: impl Read) -> Result<Zeroizing<String>, PrivateFileError> {
    let limit = usize::try_from(MAX_PRIVATE_FILE_BYTES)
        .map_err(|_| too_large())?
        .checked_add(1)
        .ok_or_else(too_large)?;
    let mut buffer = Zeroizing::new(vec![0_u8; limit]);
    let mut bounded = reader.take(MAX_PRIVATE_FILE_BYTES + 1);
    let mut filled = 0;
    while filled < limit {
        let remaining = buffer.get_mut(filled..).ok_or_else(too_large)?;
        match bounded.read(remaining) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    if filled as u64 > MAX_PRIVATE_FILE_BYTES {
        return Err(too_large());
    }
    // Validate before moving ownership so no invalid bytes become a string,
    // then reuse the same allocation without copying secret data.
    let read = buffer.get(..filled).ok_or_else(too_large)?;
    std::str::from_utf8(read).map_err(|_| invalid_utf8())?;
    buffer.truncate(filled);
    let bytes = std::mem::take(&mut *buffer);
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Zeroizing::new(text)),
        Err(error) => {
            let mut bytes = Zeroizing::new(error.into_bytes());
            bytes.zeroize();
            Err(invalid_utf8())
        }
    }
}

/// The error for a private file that is not valid UTF-8.
fn invalid_utf8() -> PrivateFileError {
    io::Error::new(io::ErrorKind::InvalidData, "private file is not UTF-8").into()
}

/// The error for a private file that is larger than [`MAX_PRIVATE_FILE_BYTES`].
fn too_large() -> PrivateFileError {
    io::Error::new(io::ErrorKind::InvalidData, "private file is too large").into()
}

/// The permission bits of a file that group or other users can access.
#[cfg(unix)]
fn shared_access_mode(metadata: &cap_std::fs::Metadata) -> Option<u32> {
    use cap_std::fs::PermissionsExt;

    let mode = metadata.permissions().mode() & 0o777;
    (mode & 0o077 != 0).then_some(mode)
}

/// Platforms without Unix permission bits have nothing to check.
#[cfg(not(unix))]
fn shared_access_mode(_metadata: &cap_std::fs::Metadata) -> Option<u32> {
    None
}

/// Set the Unix permission bits of the file at `path`.
///
/// Test-only: fixtures need owner-only and deliberately open files.
///
/// # Errors
///
/// Returns the I/O error when the file cannot be opened or changed.
#[cfg(all(test, unix))]
pub(crate) fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use cap_std::fs::{Permissions, PermissionsExt};

    let (parent, name) = parent_and_name(path)?;
    open_parent(parent)?.set_permissions(name, Permissions::from_mode(mode))
}

/// Write `contents` to the file at `path`, creating or truncating it.
///
/// Test-only convenience over [`create_file`].
///
/// # Errors
///
/// Returns the I/O error from [`create_file`] or from the write.
#[cfg(test)]
pub(crate) fn write_string(path: &Path, contents: &str) -> io::Result<()> {
    use std::io::Write;

    create_file(path)?.write_all(contents.as_bytes())
}

#[cfg(test)]
mod tests;
