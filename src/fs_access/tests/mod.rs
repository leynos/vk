//! Tests for the capability-based file helpers.

mod private_file;

use std::io::{ErrorKind, Write};
use std::path::Path;

use super::{
    PrivateFileError, create_file, parent_and_name, read_private_file, read_to_string, write_string,
};

#[test]
fn a_file_round_trips_through_its_parent_directory() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let path = dir.path().join("note.txt");
    let mut file = create_file(&path).expect("create");
    file.write_all(b"hello").expect("write");
    drop(file);

    assert_eq!(
        read_to_string(&path).expect("read"),
        "hello",
        "the written contents must round-trip"
    );
}

#[test]
fn a_missing_file_is_not_found() {
    let dir = tempfile::tempdir().expect("temporary directory");

    let error = read_to_string(&dir.path().join("absent")).expect_err("absent file");

    assert_eq!(
        error.kind(),
        ErrorKind::NotFound,
        "a missing file must report NotFound"
    );
}

#[test]
fn a_missing_parent_directory_fails_both_helpers() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let path = dir.path().join("no-such-dir").join("note.txt");

    assert_eq!(
        create_file(&path).expect_err("no parent").kind(),
        ErrorKind::NotFound,
        "create_file must reject a missing parent"
    );
    assert_eq!(
        read_to_string(&path).expect_err("no parent").kind(),
        ErrorKind::NotFound,
        "read_to_string must reject a missing parent"
    );
}

#[test]
fn a_directory_cannot_be_created_as_a_file() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let target = dir.path().join("sub");
    cap_std::fs::Dir::open_ambient_dir(dir.path(), cap_std::ambient_authority())
        .and_then(|root| root.create_dir("sub"))
        .expect("directory");

    assert!(
        create_file(&target).is_err(),
        "a directory cannot be a file"
    );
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

    assert_eq!(
        error.kind(),
        ErrorKind::InvalidData,
        "invalid UTF-8 must report InvalidData"
    );
}

#[test]
fn a_path_without_a_file_name_is_refused_by_both_helpers() {
    let root = Path::new("/");

    assert_eq!(
        create_file(root).expect_err("no name").kind(),
        ErrorKind::InvalidInput,
        "create_file must reject a path without a file name"
    );
    assert_eq!(
        read_to_string(root).expect_err("no name").kind(),
        ErrorKind::InvalidInput,
        "read_to_string must reject a path without a file name"
    );
}

#[test]
fn a_bare_relative_name_falls_back_to_the_current_directory() {
    let (parent, name) = parent_and_name(Path::new("note.txt")).expect("split");

    assert_eq!(
        parent,
        Path::new("."),
        "a bare name has the current directory as parent"
    );
    assert_eq!(name, "note.txt", "the filename must be preserved");
}

#[test]
fn creating_an_existing_file_truncates_it() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let path = dir.path().join("note.txt");
    write_string(&path, "a long first body").expect("first write");

    write_string(&path, "short").expect("second write");

    assert_eq!(
        read_to_string(&path).expect("read"),
        "short",
        "truncating create must replace existing contents"
    );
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
    assert!(
        read_to_string(&link).is_err(),
        "an escaping symlink must be refused"
    );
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
