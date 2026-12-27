//! Behaviour of trusted token-file pools, selection and duplicate rejection.

mod properties;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ortho_config::MapEnv;
use rstest::rstest;
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::{Host, host};
use crate::fs_access::{PrivateFileError, read_private_file};
use crate::reply::host_config::{Credentials, HostError, load};

/// A short deadline for synchronous host-file tests.
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

/// Load a pool and resolve an explicit lifecycle login without launching gh.
async fn credentials(env: &MapEnv, selector: Option<&str>) -> Result<Credentials, HostError> {
    let pending = load(env, deadline(), selector, read_private_file).await?;
    pending
        .resolve(async || panic!("configured login must skip gh"))
        .await
}

/// Paths opened by the recording reader.
type PathLog = Arc<Mutex<Vec<PathBuf>>>;
/// Permission-checked reader that records every path opened.
type RecordingRead =
    Box<dyn Fn(&Path) -> Result<Zeroizing<String>, PrivateFileError> + Send + 'static>;

/// Opened paths and the reader that observed them.
struct RecordedReader {
    paths: PathLog,
    read: RecordingRead,
}

/// Wrap the real private reader and record every path opened.
fn recording_reader() -> RecordedReader {
    let paths: PathLog = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&paths);
    let read: RecordingRead = Box::new(move |path: &Path| {
        log.lock()
            .expect("record path access")
            .push(path.to_path_buf());
        read_private_file(path)
    });
    RecordedReader { paths, read }
}

/// Write a two-entry configuration with an explicit lifecycle login.
fn configure_pool(host: &Host, files: &str) -> std::io::Result<()> {
    host.configure(&format!(
        "github_token_files = {files}\nlifecycle_login = 'owner'"
    ))
}

#[rstest]
#[case::conflict(
    "github_token_file='~/credential'\ngithub_token_files=['~/credential']\nlifecycle_login='owner'",
    "conflicting_token_sources"
)]
#[case::conflict_empty(
    "github_token_file='~/credential'\ngithub_token_files=[]\nlifecycle_login='owner'",
    "conflicting_token_sources"
)]
#[case::empty_pool("github_token_files=[]\nlifecycle_login='owner'", "empty_token_pool")]
#[case::absent("lifecycle_login='owner'", "invalid_configuration")]
#[case::bad_file_type(
    "github_token_file=7\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::bad_list_type(
    "github_token_files='~/credential'\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::bad_list_item(
    "github_token_files=['~/credential', 3]\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::relative(
    "github_token_files=['credential']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::other_home(
    "github_token_files=['~other/key']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::unclosed_placeholder(
    "github_token_files=['${CREDENTIALS_DIRECTORY/key']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::unsupported_placeholder(
    "github_token_files=['${OTHER}/key']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::placeholder_without_suffix(
    "github_token_files=['${CREDENTIALS_DIRECTORY}']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::placeholder_empty_suffix(
    "github_token_files=['${CREDENTIALS_DIRECTORY}/']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::placeholder_parent(
    "github_token_files=['${CREDENTIALS_DIRECTORY}/../key']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::placeholder_empty_component(
    "github_token_files=['${CREDENTIALS_DIRECTORY}/a//key']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::placeholder_inner_current_directory(
    "github_token_files=['${CREDENTIALS_DIRECTORY}/a/./key']\nlifecycle_login='owner'",
    "invalid_configuration"
)]
#[case::duplicate_path(
    "github_token_files=['~/credential', '~/credential']\nlifecycle_login='owner'",
    "duplicate_token_name"
)]
#[case::duplicate_name(
    "github_token_files=['~/a/key', '~/b/key']\nlifecycle_login='owner'",
    "duplicate_token_name"
)]
#[case::selection_required(
    "github_token_files=['~/credential', '~/second']\nlifecycle_login='owner'",
    "credential_selection_required"
)]
#[case::unknown_selector(
    "github_token_files=['~/credential', '~/second']\nlifecycle_login='owner'",
    "unknown_reply_credential"
)]
#[case::singular_selector(
    "github_token_file='~/credential'\nlifecycle_login='owner'",
    "unknown_reply_credential"
)]
#[tokio::test]
async fn rejects_invalid_pool_configuration_before_token_io(
    host: std::io::Result<Host>,
    #[case] settings: &str,
    #[case] expected: &str,
) -> std::io::Result<()> {
    let fixture = host?;
    fixture.configure(settings)?;
    let config = fixture.directory.path().join("vk/config.toml");
    let selector = match expected {
        "unknown_reply_credential" => Some("missing"),
        _ => None,
    };
    let RecordedReader { paths, read } = recording_reader();
    let error = load(&fixture.env, deadline(), selector, read)
        .await
        .expect_err("invalid pool must fail closed");
    assert_eq!(error.code, expected, "wrong diagnostic for {settings}");
    assert_eq!(error.mode, None, "configuration errors carry no mode");
    assert_eq!(
        paths
            .lock()
            .expect("read path log")
            .iter()
            .cloned()
            .collect::<Vec<_>>(),
        [config],
        "validation must finish before any token file is opened"
    );
    Ok(())
}

#[rstest]
#[tokio::test]
async fn oversized_pool_is_rejected_before_token_io(
    host: std::io::Result<Host>,
) -> std::io::Result<()> {
    let fixture = host?;
    let entries = vec!["'~/key'"; super::super::pool::MAX_ENTRIES + 1].join(", ");
    configure_pool(&fixture, &format!("[{entries}]"))?;
    let config = fixture.directory.path().join("vk/config.toml");
    let RecordedReader { paths, read } = recording_reader();
    let error = load(&fixture.env, deadline(), None, read)
        .await
        .expect_err("oversized pool must fail closed");
    assert_eq!(
        error.code, "invalid_configuration",
        "oversized lists are malformed configuration"
    );
    assert_eq!(
        paths.lock().expect("read path log").clone(),
        [config],
        "oversized lists fail before opening credentials"
    );
    Ok(())
}

#[rstest]
#[case(None, "invalid_configuration")]
#[case(Some(""), "invalid_configuration")]
#[case(Some("relative"), "invalid_configuration")]
#[tokio::test]
async fn placeholder_requires_an_absolute_credentials_directory(
    host: std::io::Result<Host>,
    #[case] value: Option<&str>,
    #[case] expected: &str,
) -> std::io::Result<()> {
    let fixture = host?;
    configure_pool(&fixture, "['${CREDENTIALS_DIRECTORY}/reply-reviewer-a']")?;
    let mut env = fixture.env.clone();
    match value {
        Some(directory) => env.insert("CREDENTIALS_DIRECTORY", directory),
        None => env.remove("CREDENTIALS_DIRECTORY"),
    }
    let error = credentials(&env, None)
        .await
        .expect_err("invalid credentials directory must fail closed");
    assert_eq!(error.code, expected, "wrong placeholder diagnostic");
    Ok(())
}

#[rstest]
#[tokio::test]
async fn expands_credentials_directory_and_selects_by_basename(
    host: std::io::Result<Host>,
) -> std::io::Result<()> {
    let fixture = host?;
    let secrets = fixture.directory.path().join("secrets");
    fixture.write_file("secrets/reply-reviewer-a", "  synthetic-a\r\n")?;
    fixture.write_file("secrets/reply-reviewer-b", "synthetic-b\n")?;
    configure_pool(
        &fixture,
        "['${CREDENTIALS_DIRECTORY}/./reply-reviewer-a', \
         '${CREDENTIALS_DIRECTORY}/reply-reviewer-b']",
    )?;
    let env = fixture.env_with("CREDENTIALS_DIRECTORY", &secrets);
    let selected = credentials(&env, Some("reply-reviewer-b"))
        .await
        .expect("select the second pool entry");
    assert!(
        selected.token.as_str() == "synthetic-b",
        "select the named credential only"
    );
    assert_eq!(
        selected.origin, "https://api.github.com",
        "pin the trusted origin"
    );
    let first = credentials(&env, Some("reply-reviewer-a"))
        .await
        .expect("select the normalized leading current-directory entry");
    assert!(
        first.token.as_str() == "synthetic-a",
        "normalize leading current-directory components"
    );
    let missing = credentials(&env, Some("Reply-Reviewer-B"))
        .await
        .expect_err("names are matched case sensitively");
    assert_eq!(
        missing.code, "unknown_reply_credential",
        "wrong diagnostic for a mismatched name"
    );
    let required = credentials(&env, None)
        .await
        .expect_err("multiple entries require an explicit selector");
    assert_eq!(
        required.code, "credential_selection_required",
        "wrong diagnostic when the selector is omitted"
    );
    assert!(
        !format!("{selected:?}").contains("synthetic")
            && !format!("{selected:?}").contains("secrets"),
        "debug output must redact the credential"
    );
    Ok(())
}

#[rstest]
#[case(None, "synthetic")]
#[case(Some("credential"), "synthetic")]
#[tokio::test]
async fn single_entry_pool_selects_without_or_with_matching_selector(
    host: std::io::Result<Host>,
    #[case] selector: Option<&str>,
    #[case] expected: &str,
) -> std::io::Result<()> {
    let fixture = host?;
    configure_pool(&fixture, "['~/credential']")?;
    let selected = credentials(&fixture.env, selector)
        .await
        .expect("one-entry pool uses its sole file");
    assert!(
        selected.token.as_str() == expected,
        "wrong token for the sole entry"
    );
    Ok(())
}

#[rstest]
#[tokio::test]
async fn rejects_duplicate_paths_after_expansion(
    host: std::io::Result<Host>,
) -> std::io::Result<()> {
    let fixture = host?;
    configure_pool(
        &fixture,
        "['~/credential', '${CREDENTIALS_DIRECTORY}/credential']",
    )?;
    let env = fixture.env_with("CREDENTIALS_DIRECTORY", fixture.directory.path());
    let error = credentials(&env, None)
        .await
        .expect_err("duplicate resolved paths must fail");
    assert_eq!(
        error.code, "duplicate_token_name",
        "wrong duplicate-path diagnostic"
    );
    Ok(())
}

#[rstest]
#[case::missing(None, "token_file_unreadable")]
#[case::empty(Some(" \n"), "token_file_empty")]
#[case::malformed(Some("two words"), "token_file_invalid")]
#[tokio::test]
async fn validates_unselected_pool_members(
    host: std::io::Result<Host>,
    #[case] contents: Option<&str>,
    #[case] expected: &str,
) -> std::io::Result<()> {
    let fixture = host?;
    configure_pool(&fixture, "['~/credential', '~/second']")?;
    if let Some(text) = contents {
        fixture.write_file("second", text)?;
    }
    let error = credentials(&fixture.env, Some("credential"))
        .await
        .expect_err("every pool member must validate");
    assert_eq!(error.code, expected, "wrong unselected-member diagnostic");
    assert_eq!(error.mode, None, "token content errors carry no mode");
    Ok(())
}

#[cfg(unix)]
#[rstest]
#[tokio::test]
async fn rejects_unselected_permissive_pool_member(
    host: std::io::Result<Host>,
) -> std::io::Result<()> {
    let fixture = host?;
    configure_pool(&fixture, "['~/credential', '~/second']")?;
    let second = fixture.write_file("second", "synthetic-second")?;
    crate::fs_access::set_mode(&second, 0o640)?;
    let error = credentials(&fixture.env, Some("credential"))
        .await
        .expect_err("an exposed pool member must stop the command");
    assert_eq!(
        (error.code, error.mode),
        ("token_file_too_permissive", Some(0o640)),
        "report the exposed member's mode without its path"
    );
    Ok(())
}

#[rstest]
#[tokio::test]
async fn rejects_duplicate_trimmed_token_values(
    host: std::io::Result<Host>,
) -> std::io::Result<()> {
    let fixture = host?;
    configure_pool(&fixture, "['~/credential', '~/second']")?;
    fixture.write_file("second", " synthetic \n")?;
    let error = credentials(&fixture.env, Some("credential"))
        .await
        .expect_err("duplicate token values must fail closed");
    assert_eq!(
        error.code, "duplicate_token_value",
        "duplicate credentials need their own diagnostic"
    );
    Ok(())
}
