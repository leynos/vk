//! Behaviour of trusted reply settings, file boundaries and lifecycle policy.

use std::time::Duration;

use ortho_config::MapEnv;
use rstest::{fixture, rstest};
use tempfile::TempDir;
use tokio::time::Instant;

use super::{HostError, load, validate_origin, validate_token};
use crate::fs_access::{open_owned_dir, write_string};

mod pool;

/// A private default config and token under an injected home.
struct Host {
    /// Owns the synthetic home directory for the duration of each test.
    directory: TempDir,
    /// The child settings used for lookup.
    env: MapEnv,
}

impl Host {
    /// Replace the settings for one test, leaving unrelated sections intact.
    fn configure(&self, reply: &str) -> std::io::Result<()> {
        let path = self.directory.path().join("vk/config.toml");
        write_string(
            &path,
            &format!("[cmds.reply]\ntrack = true\n[reply]\n{reply}"),
        )?;
        #[cfg(unix)]
        crate::fs_access::set_mode(&path, 0o600)?;
        Ok(())
    }

    /// Write a private credential file beneath the temporary home.
    fn write_file(&self, relative: &str, contents: &str) -> std::io::Result<std::path::PathBuf> {
        let path = self.directory.path().join(relative);
        if let Some(parent) = path.parent() {
            open_owned_dir(parent)?;
        }
        write_string(&path, contents)?;
        #[cfg(unix)]
        crate::fs_access::set_mode(&path, 0o600)?;
        Ok(path)
    }

    /// Clone the injected environment with one additional variable.
    fn env_with(&self, key: &str, value: impl AsRef<std::ffi::OsStr>) -> MapEnv {
        let mut env = self.env.clone();
        env.insert(key, value);
        env
    }
}

/// Write a valid simulated credential and isolate both lookup locations.
#[fixture]
fn host() -> std::io::Result<Host> {
    let directory = tempfile::tempdir()?;
    open_owned_dir(&directory.path().join("vk"))?;
    let path = directory.path().join("credential");
    write_string(&path, "  synthetic\r\n")?;
    #[cfg(unix)]
    crate::fs_access::set_mode(&path, 0o600)?;
    let env = MapEnv::new()
        .with_var("XDG_CONFIG_HOME", directory.path())
        .with_var("HOME", directory.path())
        .with_var("PATH", directory.path())
        .with_var("VK_CONFIG_PATH", "/invalid/override")
        .with_var("GITHUB_API_URL", "https://example.net");
    Ok(Host { directory, env })
}

/// The fixture includes no real command to start.
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

#[rstest]
#[tokio::test]
async fn override_uses_only_default_host_file(host: std::io::Result<Host>) -> std::io::Result<()> {
    let host = host?;
    host.configure("github_token_file = '~/credential'\nlifecycle_login = 'owner'")?;
    let credentials = load(
        &host.env,
        deadline(),
        None,
        crate::fs_access::read_private_file,
    )
    .await
    .expect("valid credential")
    .resolve(async || panic!("configured login must skip gh"))
    .await
    .expect("valid login");
    assert_eq!(credentials.lifecycle, "owner", "explicit login must win");
    assert_eq!(
        credentials.origin, "https://api.github.com",
        "pin the origin"
    );
    assert!(
        credentials.token.as_str() == "synthetic",
        "trim the one record"
    );
    assert!(
        !format!("{credentials:?}").contains("synthetic"),
        "redact the credential"
    );
    Ok(())
}

#[rstest]
#[case::unknown_key(
    "github_token_file = '~/credential'\nunknown = 1",
    HostError::from("invalid_configuration")
)]
#[case::absent("", HostError::from("invalid_configuration"))]
#[case::relative(
    "github_token_file = 'credential'",
    HostError::from("invalid_configuration")
)]
#[case::other_home(
    "github_token_file = '~other/key'",
    HostError::from("invalid_configuration")
)]
#[case::missing(
    "github_token_file = '~/missing'",
    HostError::from("token_file_unreadable")
)]
#[case::untrusted(
    "github_token_file = '~/credential'",
    HostError::from("lifecycle_identity_untrusted")
)]
#[case::invalid_override(
    "github_token_file = '~/credential'\nlifecycle_login = 'null'",
    HostError::from("invalid_lifecycle_login")
)]
#[case::missing_gh(
    "github_token_file = '~/credential'\ntrust_gh_lifecycle_account = true",
    HostError::from("lifecycle_identity_unavailable")
)]
#[tokio::test]
async fn rejects_untrusted_settings(
    host: std::io::Result<Host>,
    #[case] settings: &str,
    #[case] expected: HostError,
) -> std::io::Result<()> {
    let host = host?;
    host.configure(settings)?;
    let result = async {
        let pending = load(
            &host.env,
            deadline(),
            None,
            crate::fs_access::read_private_file,
        )
        .await?;
        pending
            .resolve(async || Err("lifecycle_identity_unavailable"))
            .await
    };
    let code = result.await.expect_err("must fail closed");
    assert_eq!(
        (code.code, code.mode),
        (expected.code, expected.mode),
        "wrong host error for {settings}"
    );
    Ok(())
}

#[cfg(unix)]
#[rstest]
#[case(std::path::Path::new("credential"), "token_file_too_permissive")]
#[case(std::path::Path::new("vk/config.toml"), "config_too_permissive")]
#[tokio::test]
async fn rejects_group_read(
    host: std::io::Result<Host>,
    #[case] file: &std::path::Path,
    #[case] expected: &str,
) -> std::io::Result<()> {
    let host = host?;
    host.configure("github_token_file = '~/credential'\nlifecycle_login = 'owner'")?;
    crate::fs_access::set_mode(&host.directory.path().join(file), 0o640)?;
    let code = load(
        &host.env,
        deadline(),
        None,
        crate::fs_access::read_private_file,
    )
    .await
    .expect_err("shared file");
    assert_eq!(code.mode, Some(0o640), "report the exposed permissions");
    assert_eq!(code.code, expected, "reject non-private {file:?}");
    Ok(())
}

#[cfg(unix)]
#[rstest]
#[case(std::path::Path::new("credential"))]
#[case(std::path::Path::new("vk/config.toml"))]
#[tokio::test]
async fn accepts_read_only_private_files(
    host: std::io::Result<Host>,
    #[case] file: &std::path::Path,
) -> std::io::Result<()> {
    let host = host?;
    host.configure("github_token_file = '~/credential'\nlifecycle_login = 'owner'")?;
    crate::fs_access::set_mode(&host.directory.path().join(file), 0o400)?;
    let credentials = load(
        &host.env,
        deadline(),
        None,
        crate::fs_access::read_private_file,
    )
    .await
    .expect("private read-only file")
    .resolve(async || panic!("configured login must skip gh"))
    .await
    .expect("valid login");
    assert!(
        credentials.token.as_str() == "synthetic",
        "read-only private files must be accepted"
    );
    Ok(())
}

#[test]
fn accepts_maximum_record() {
    let record = "x".repeat(255);
    assert!(
        validate_token(&record) == Ok(record.as_str()),
        "accept all 255 printable bytes"
    );
}

#[rstest]
#[case::blank(" \t\n", Err("token_file_empty"))]
#[case::two_records("first\nsecond", Err("token_file_invalid"))]
#[case::space("two words", Err("token_file_invalid"))]
#[case::control("word\x7f", Err("token_file_invalid"))]
#[case::unicode("xé", Err("token_file_invalid"))]
#[case::too_long(&"a".repeat(256), Err("token_file_invalid"))]
#[case::literal("#literal", Ok("#literal"))]
#[case::surrounded(" \tvalue\r\n", Ok("value"))]
fn validates_one_record(#[case] record: &str, #[case] expected: Result<&str, &str>) {
    assert!(
        validate_token(record) == expected,
        "unexpected record result"
    );
}

#[rstest]
#[case("http://example.net")]
#[case("https://example.net/?query")]
#[case("https://user@github.com")]
#[case("http://127.0.0.1:90/path")]
#[case("file:///tmp")]
fn refuses_unsafe_origin(#[case] origin: &str) {
    assert!(validate_origin(origin).is_err(), "unsafe origin {origin}");
}

#[rstest]
#[case::empty(b"", Err("lifecycle_identity_unavailable"))]
#[case::empty_line(b"\n", Err("lifecycle_identity_unavailable"))]
#[case::invalid_utf8(b"\xff", Err("lifecycle_identity_unavailable"))]
#[case::null(b"null\n", Err("invalid_lifecycle_login"))]
#[case::two_lines(b"owner\nother\n", Err("invalid_lifecycle_login"))]
#[case::invalid_chars(b"owner.bot", Err("invalid_lifecycle_login"))]
#[case::too_long(&[b'x'; 101], Err("invalid_lifecycle_login"))]
#[case::line(b"Name_1-2\n", Ok("Name_1-2"))]
#[case::bare(b"Name_1-2", Ok("Name_1-2"))]
#[tokio::test]
async fn parses_one_login(#[case] output: &[u8], #[case] expected: Result<&str, &str>) {
    let login = super::lifecycle::resolve(None, true, async || {
        super::gh::parse_output(output).map(str::to_owned)
    })
    .await;
    assert_eq!(
        login,
        expected.map(str::to_owned),
        "accept one valid login with at most one trailing newline"
    );
}

proptest::proptest! {
    #[test]
    fn accepted_token_never_contains_whitespace(text in ".{0,260}") {
        if let Ok(record) = validate_token(&text) {
            proptest::prop_assert!(!record.chars().any(char::is_whitespace));
        }
    }
}

#[rstest]
#[case::configured(Some("pinned"), true, Ok("pinned"))]
#[case::invalid_override(Some("bad login"), true, Err("invalid_lifecycle_login"))]
#[case::not_trusted(None, false, Err("lifecycle_identity_untrusted"))]
#[tokio::test]
async fn policy_skips_lookup(
    #[case] configured: Option<&str>,
    #[case] trusted: bool,
    #[case] expected: Result<&str, &'static str>,
) {
    let result = super::lifecycle::resolve(configured.map(str::to_owned), trusted, async || {
        panic!("an override or missing trust must prevent any lookup");
    })
    .await;
    assert_eq!(
        result,
        expected.map(str::to_owned),
        "unexpected identity policy result"
    );
}

#[rstest]
#[case::trusted(Ok("active"), Ok("active"))]
#[case::malformed(Ok("null"), Err("invalid_lifecycle_login"))]
#[case::missing(
    Err("lifecycle_identity_unavailable"),
    Err("lifecycle_identity_unavailable")
)]
#[case::expired(Err("timeout"), Err("timeout"))]
#[tokio::test]
async fn trusted_lookup_propagates_result(
    #[case] answer: Result<&str, &'static str>,
    #[case] expected: Result<&str, &'static str>,
) {
    let result = super::lifecycle::resolve(None, true, async || answer.map(str::to_owned)).await;
    assert_eq!(result, expected.map(str::to_owned), "wrong lookup result");
}

#[tokio::test]
async fn injected_reader_rejects_invalid_origin_before_token_access() {
    let home = tempfile::tempdir().expect("absolute home");
    let env = MapEnv::new().with_var("HOME", home.path());
    let (sender, paths) = std::sync::mpsc::channel();
    let error = load(&env, deadline(), None, move |path| {
        let _ = sender.send(path.to_path_buf());
        Ok(zeroize::Zeroizing::new(
            "[reply]\ngithub_token_file = '~/token'\napi_origin = 'http://example.org'".into(),
        ))
    })
    .await
    .expect_err("reject remote plaintext origin");
    assert_eq!(
        paths.into_iter().collect::<Vec<_>>(),
        [home.path().join(".config/vk/config.toml")],
        "an invalid origin must prevent token reads"
    );
    assert_eq!(
        error.code, "invalid_configuration",
        "invalid origin must fail closed"
    );
}

#[rstest]
#[case(None, "home/example/.config/vk/config.toml")]
#[case(Some(""), "home/example/.config/vk/config.toml")]
#[case(Some("checkout"), "home/example/.config/vk/config.toml")]
#[case(Some("/trusted"), "trusted/vk/config.toml")]
#[tokio::test]
async fn reply_uses_absolute_host_paths(#[case] xdg: Option<&str>, #[case] expected: &str) {
    let root = tempfile::tempdir().expect("create host path sandbox");
    let mut env = MapEnv::new().with_var("HOME", root.path().join("home/example"));
    if let Some(value) = xdg {
        let path = value.strip_prefix('/').map_or_else(
            || std::path::PathBuf::from(value),
            |relative| root.path().join(relative),
        );
        env = env.with_var("XDG_CONFIG_HOME", path);
    }
    let (sender, paths) = std::sync::mpsc::channel();
    let result = load(&env, deadline(), None, move |path| {
        let _ = sender.send(path.to_path_buf());
        Ok(zeroize::Zeroizing::new(String::new()))
    })
    .await;
    assert!(
        result.is_err(),
        "an empty configuration cannot supply a credential"
    );
    assert_eq!(
        paths.into_iter().collect::<Vec<_>>(),
        [root.path().join(expected)],
        "wrong host path for {xdg:?}"
    );
}
