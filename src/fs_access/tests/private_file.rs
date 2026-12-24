//! Size, UTF-8 and growth limits for private-file reads.

use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;

use super::super::{
    MAX_PRIVATE_FILE_BYTES, PrivateFileError, create_file, read_bounded, read_private_file,
};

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

#[test]
fn a_file_that_grows_past_the_limit_during_the_read_is_rejected() {
    let grown = vec![b'a'; private_file_limit() + 1];
    let error = read_bounded(&grown[..]).expect_err("growing input must fail");

    assert!(
        matches!(error, PrivateFileError::Io(ref io) if io.kind() == ErrorKind::InvalidData),
        "the post-read byte limit must still reject a growing file"
    );
}

#[test]
fn chunked_reads_reject_invalid_utf8_after_refilling() {
    let bytes = [0xff_u8; 8];
    let mut chunked = Chunked {
        bytes: &bytes,
        pos: 0,
    };
    let error = read_bounded(&mut chunked).expect_err("invalid UTF-8 must fail");

    assert!(
        matches!(error, PrivateFileError::Io(ref io) if io.kind() == ErrorKind::InvalidData),
        "invalid UTF-8 must be reported as invalid data"
    );
}

/// Yield bytes in small chunks so the read loop refills more than once.
struct Chunked<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let remaining = self.bytes.get(self.pos..).unwrap_or_default();
        let count = remaining.len().min(out.len()).min(3);
        if let (Some(destination), Some(source)) = (out.get_mut(..count), remaining.get(..count)) {
            destination.copy_from_slice(source);
        }
        self.pos += count;
        Ok(count)
    }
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
    super::super::set_mode(path, 0o600).expect("chmod 600");
}
