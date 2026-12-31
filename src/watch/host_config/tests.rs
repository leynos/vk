//! Tests for locating and validating host configuration.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ortho_config::MapEnv;
use rstest::rstest;
use tempfile::TempDir;

use super::{HostConfigError, load, locate};
use crate::fs_access::write_string;
use crate::watch::api::ApiOrigin;
use crate::watch::budget::Reserves;

/// Write `contents` as a host configuration and return its path.
fn host_file(contents: &str) -> (TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("watch-host.toml");
    write_string(&path, contents).expect("write host configuration");
    #[cfg(unix)]
    crate::fs_access::set_mode(&path, 0o600).expect("secure host fixture");
    (directory, path)
}

#[rstest]
#[case::explicit(&[("VK_WATCH_HOST_CONFIG", "/etc/vk/host.toml"), ("HOME", "/h")], "/etc/vk/host.toml")]
#[case::xdg(&[("XDG_CONFIG_HOME", "/x"), ("HOME", "/h")], "/x/vk/watch-host.toml")]
#[case::relative(&[("XDG_CONFIG_HOME", "local"), ("HOME", "/h")], "/h/.config/vk/watch-host.toml")]
#[case::home(&[("HOME", "/h")], "/h/.config/vk/watch-host.toml")]
#[case::empty_values_ignored(
    &[("VK_WATCH_HOST_CONFIG", ""), ("XDG_CONFIG_HOME", ""), ("HOME", "/h")],
    "/h/.config/vk/watch-host.toml"
)]
fn locates_the_host_file(#[case] variables: &[(&str, &str)], #[case] expected: &str) {
    let root = tempfile::tempdir().expect("create host path sandbox");
    let native = |value: &str| {
        value
            .strip_prefix('/')
            .map_or_else(|| PathBuf::from(value), |path| root.path().join(path))
    };
    let env = variables.iter().fold(MapEnv::new(), |env, (key, value)| {
        env.with_var(*key, native(value))
    });
    assert_eq!(
        locate(&env),
        Ok(native(expected)),
        "unexpected host configuration location"
    );
}

#[cfg(unix)]
#[rstest]
#[case(0o644, true)]
#[case(0o664, false)]
#[case(0o602, false)]
fn checks_host_writers(#[case] mode: u32, #[case] accepted: bool) -> std::io::Result<()> {
    let (_dir, path) = host_file("app_id = 1");
    crate::fs_access::set_mode(&path, mode)?;
    assert_eq!(
        load(&path).is_ok(),
        accepted,
        "unexpected result for {mode:o}"
    );
    Ok(())
}

#[test]
fn location_needs_a_home() {
    assert_eq!(
        locate(&MapEnv::new()),
        Err(HostConfigError::NoConfigDirectory),
        "no variable locates a configuration directory"
    );
}

#[test]
fn applies_defaults_beside_the_file() {
    let (directory, path) = host_file("app_id = 6169914\n");
    let config = load(&path).expect("minimal configuration is valid");
    assert_eq!(
        config.app_id, "6169914",
        "numeric App IDs become the issuer"
    );
    assert_eq!(
        config.private_key_path,
        directory.path().join("github-app.pem"),
        "the key defaults to github-app.pem beside the file"
    );
    assert_eq!(config.api_origin, ApiOrigin::github(), "default origin");
    assert_eq!(
        (config.poll_min, config.poll_max),
        (Duration::from_secs(60), Duration::from_secs(120)),
        "default polling interval is 60-120 seconds"
    );
    assert_eq!(
        config.reserves,
        Reserves {
            rest: 1500,
            graphql: 1000
        },
        "by default watch leaves 1500 REST calls and 1000 GraphQL points unspent"
    );
}

#[test]
fn accepts_every_documented_key() {
    let (_directory, path) = host_file(concat!(
        "app_id = \"Iv23liExample\"\n",
        "private_key_path = \"/keys/app.pem\"\n",
        "api_origin = \"http://127.0.0.1:9\"\n",
        "poll_interval_min = \"200ms\"\n",
        "poll_interval_max = \"1s\"\n",
        "rest_reserve = 250\n",
        "graphql_reserve = 0\n",
    ));
    let config = load(&path).expect("full configuration is valid");
    assert_eq!(config.app_id, "Iv23liExample", "client IDs are accepted");
    assert_eq!(
        config.private_key_path,
        Path::new("/keys/app.pem"),
        "an absolute key path is kept"
    );
    assert_eq!(config.poll_min, Duration::from_millis(200), "poll minimum");
    assert_eq!(
        config.reserves,
        Reserves {
            rest: 250,
            graphql: 0
        },
        "each family's reserve is read from its own key"
    );
}

#[test]
fn a_missing_file_is_reported_with_its_path() {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("watch-host.toml");
    let error = load(&path).expect_err("file is absent");
    assert!(
        matches!(&error, HostConfigError::Missing { path: shown } if shown.ends_with("watch-host.toml")),
        "a missing file is distinguished from an invalid one: {error:?}"
    );
}

#[rstest]
#[case::no_app_id("api_origin = \"https://api.github.com\"\n")]
#[case::unknown_key("app_id = 1\ngithub_token = \"x\"\n")]
#[case::bad_origin("app_id = 1\napi_origin = \"https://example.com\"\n")]
#[case::odd_app_id("app_id = \"../x\"\n")]
#[case::inverted_interval("app_id = 1\npoll_interval_min = \"5s\"\npoll_interval_max = \"1s\"\n")]
#[case::zero_interval("app_id = 1\npoll_interval_min = \"0s\"\n")]
#[case::negative_reserve("app_id = 1\nrest_reserve = -1\n")]
#[case::fractional_reserve("app_id = 1\ngraphql_reserve = 1.5\n")]
#[case::not_toml("app_id = = 1\n")]
fn rejects_invalid_files(#[case] contents: &str) {
    let (_directory, path) = host_file(contents);
    let error = load(&path).expect_err("configuration is invalid");
    assert!(
        matches!(error, HostConfigError::Invalid { .. }),
        "unexpected error for {contents:?}: {error:?}"
    );
}

#[test]
fn extends_is_refused() {
    let (directory, path) = host_file("extends = \"base.toml\"\napp_id = 1\n");
    write_string(
        &directory.path().join("base.toml"),
        "api_origin = \"http://127.0.0.1:9\"\n",
    )
    .expect("write base file");
    let error = load(&path).expect_err("extends must be refused");
    assert!(
        matches!(error, HostConfigError::Invalid { reason, .. } if reason.contains("extends")),
        "a trusted file must be self-contained: {error:?}"
    );
}

#[rstest]
#[case::at_limit(64 * 1024, true)]
#[case::over_limit(64 * 1024 + 1, false)]
fn bounds_host_file_bytes(#[case] bytes: usize, #[case] accepted: bool) {
    let mut contents = String::from("app_id = 1\n#");
    contents.extend(std::iter::repeat_n('x', bytes - contents.len()));
    let (_directory, path) = host_file(&contents);
    let result = load(&path);
    if accepted {
        assert!(
            result.is_ok(),
            "valid TOML at the limit must load: {result:?}"
        );
    } else {
        assert!(
            matches!(
                result,
                Err(HostConfigError::Invalid {
                    reason: "cannot read host file",
                    ..
                })
            ),
            "oversized valid TOML must fail the bounded read: {result:?}"
        );
    }
}
