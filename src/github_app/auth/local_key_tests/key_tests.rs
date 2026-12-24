//! Tests for loading and validating GitHub App private-key files.

use rstest::rstest;

use super::super::parse_signing_key;
use super::{owner_only_key_copy, set_mode};
use crate::fs_access::write_string;
use crate::github_app::auth::{AuthError, load_signing_key};

#[test]
fn a_file_that_is_not_a_key_is_rejected_without_quoting_it() {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("not-a-key.txt");
    write_string(&path, "hunter2\n").expect("write file");
    set_mode(&path, 0o600);
    let Err(error) = load_signing_key(&path) else {
        panic!("the key must be rejected: the file is not a key");
    };
    assert!(
        matches!(error, AuthError::KeyInvalid { .. }),
        "unexpected error: {error:?}"
    );
    assert!(
        !error.to_string().contains("hunter2"),
        "file content must not be quoted: {error}"
    );
}

#[test]
fn an_rsa_header_over_a_body_that_cannot_sign_is_rejected() {
    // The DER body is SEQUENCE { INTEGER 0 }: well-formed, but no key.
    let pem = concat!(
        "-----BEGIN RSA PRIVATE KEY-----\n",
        "MAMCAQA=\n",
        "-----END RSA PRIVATE KEY-----\n"
    );

    let parsed = parse_signing_key(pem);

    assert!(
        parsed.is_none(),
        "a body that cannot sign must fail at load, not at the first signature"
    );
}

#[test]
fn a_missing_key_reports_its_path() {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("absent.txt");
    let Err(error) = load_signing_key(&path) else {
        panic!("the key must be rejected: the key is absent");
    };
    assert!(
        matches!(&error, AuthError::KeyUnreadable { kind, .. } if *kind == std::io::ErrorKind::NotFound),
        "unexpected error: {error:?}"
    );
}

#[cfg(unix)]
#[rstest]
#[case::group_readable(0o640)]
#[case::world_readable(0o604)]
#[case::other_writable(0o602)]
fn a_key_other_users_can_reach_is_refused(#[case] mode: u32) {
    let (_directory, path) = owner_only_key_copy(mode);
    let Err(error) = load_signing_key(&path) else {
        panic!("the key must be rejected: the key is too open");
    };
    assert_eq!(
        error,
        AuthError::KeyTooPermissive {
            path: path.display().to_string(),
            mode
        },
        "a key readable or writable by others must be refused"
    );
}
