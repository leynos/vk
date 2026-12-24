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
use std::path::Path;

use cap_std::ambient_authority;
use cap_std::fs::{Dir, File};
use zeroize::Zeroizing;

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
/// skipped. The backing buffer is zeroized on every exit path, including a
/// failed UTF-8 read or a file that grows past the limit.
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
    // Read one byte past the limit so a file that grows after the metadata
    // check is still caught: `take` alone would silently truncate it.
    let mut contents = Zeroizing::new(String::new());
    let mut bounded = file.take(MAX_PRIVATE_FILE_BYTES + 1);
    bounded.read_to_string(&mut contents)?;
    if contents.len() as u64 > MAX_PRIVATE_FILE_BYTES {
        return Err(too_large());
    }
    Ok(contents)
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
mod tests {
    //! Tests for the capability-based file helpers.

    use std::io::{ErrorKind, Write};
    use std::path::Path;

    use super::{
        MAX_PRIVATE_FILE_BYTES, PrivateFileError, create_file, parent_and_name, read_private_file,
        read_to_string, write_string,
    };

    #[test]
    fn a_file_round_trips_through_its_parent_directory() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("note.txt");
        let mut file = create_file(&path).expect("create");
        file.write_all(b"hello").expect("write");
        drop(file);

        assert_eq!(read_to_string(&path).expect("read"), "hello");
    }

    #[test]
    fn a_missing_file_is_not_found() {
        let dir = tempfile::tempdir().expect("temporary directory");

        let error = read_to_string(&dir.path().join("absent")).expect_err("absent file");

        assert_eq!(error.kind(), ErrorKind::NotFound);
    }

    #[test]
    fn a_missing_parent_directory_fails_both_helpers() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("no-such-dir").join("note.txt");

        assert_eq!(
            create_file(&path).expect_err("no parent").kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            read_to_string(&path).expect_err("no parent").kind(),
            ErrorKind::NotFound
        );
    }

    #[test]
    fn a_directory_cannot_be_created_as_a_file() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let target = dir.path().join("sub");
        cap_std::fs::Dir::open_ambient_dir(dir.path(), cap_std::ambient_authority())
            .and_then(|root| root.create_dir("sub"))
            .expect("directory");

        assert!(create_file(&target).is_err());
    }

    #[test]
    fn invalid_utf8_contents_fail_the_read() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("bytes.bin");
        create_file(&path)
            .expect("create")
            .write_all(&[0xff, 0xfe])
            .expect("write");

        let error = read_to_string(&path).expect_err("not UTF-8");

        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn a_path_without_a_file_name_is_refused_by_both_helpers() {
        let root = Path::new("/");

        assert_eq!(
            create_file(root).expect_err("no name").kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            read_to_string(root).expect_err("no name").kind(),
            ErrorKind::InvalidInput
        );
    }

    #[test]
    fn a_bare_relative_name_falls_back_to_the_current_directory() {
        let (parent, name) = parent_and_name(Path::new("note.txt")).expect("split");

        assert_eq!(parent, Path::new("."));
        assert_eq!(name, "note.txt");
    }

    #[test]
    fn creating_an_existing_file_truncates_it() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("note.txt");
        write_string(&path, "a long first body").expect("first write");

        write_string(&path, "short").expect("second write");

        assert_eq!(read_to_string(&path).expect("read"), "short");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_whose_target_escapes_the_directory_is_refused() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let target = dir.path().join("target.txt");
        write_string(&target, "inside").expect("write target");
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        // `cap-std` treats an absolute symlink target as leaving the opened
        // directory, which `std::fs` would follow. The restriction is intended.
        assert!(read_to_string(&link).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn private_files_must_be_regular_files() {
        let dir = tempfile::tempdir().expect("temporary directory");
        super::set_mode(dir.path(), 0o700).expect("private directory");
        assert!(
            matches!(read_private_file(dir.path()), Err(PrivateFileError::Io(error))
                if error.kind() == ErrorKind::InvalidInput),
            "the handle must be rejected before trying to read directory data"
        );
    }

    #[test]
    fn a_private_file_at_the_limit_is_read() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("key.pem");
        let body = "a".repeat(private_file_limit());
        write_with_private_mode(&path, body.as_bytes());

        assert_eq!(
            read_private_file(&path)
                .expect("read at the limit")
                .as_str(),
            body,
            "a file exactly at the limit is not rejected"
        );
    }

    #[test]
    fn a_private_file_past_the_limit_is_rejected() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("key.pem");
        // One byte over the limit: the metadata check catches it.
        write_with_private_mode(&path, &vec![b'a'; private_file_limit() + 1]);

        assert!(
            matches!(read_private_file(&path), Err(PrivateFileError::Io(_))),
            "a file over 64 KiB is refused"
        );
    }

    /// The private-file size limit as a `usize`, for building test bodies.
    fn private_file_limit() -> usize {
        usize::try_from(MAX_PRIVATE_FILE_BYTES).expect("64 KiB fits in a usize")
    }

    /// Write `bytes` to `path` and set owner-only permissions where the
    /// platform has them, so the permission check does not fail the read.
    fn write_with_private_mode(path: &Path, bytes: &[u8]) {
        let mut file = create_file(path).expect("create");
        file.write_all(bytes).expect("write");
        drop(file);
        #[cfg(unix)]
        super::set_mode(path, 0o600).expect("chmod 600");
    }
}
