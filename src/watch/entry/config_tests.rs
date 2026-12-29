//! Tests for watch configuration provenance across loader sources.

use camino::Utf8Path;
use std::sync::Arc;

use ortho_config::MapEnv;
use rstest::rstest;

use super::{WatchArgs, with_command_line_only_fields};
use crate::config_loader::load_subcommand_args_with_env;

/// Keep discovery inside the sandbox, including platform-specific roots.
fn sandbox_env(dir: &Utf8Path) -> MapEnv {
    [
        "APPDATA",
        "LOCALAPPDATA",
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_CONFIG_DIRS",
    ]
    .into_iter()
    .fold(MapEnv::new().with_current_dir(dir), |env, key| {
        env.with_var(key, dir)
    })
}

/// Exercise every invocation field when present and when absent in argv.
fn cli_arguments(enabled: bool) -> WatchArgs {
    WatchArgs {
        target: "https://github.com/o/r/pull/1".into(),
        required: enabled,
        expect_head: enabled.then(|| "a".repeat(40)),
        follow_head: enabled,
        json: enabled,
        stream: enabled,
        no_input: enabled,
        ..WatchArgs::default()
    }
}

/// Load one wrong-typed setting through the requested source.
fn load_setting(
    source: &str,
    field: &str,
    dir: &Utf8Path,
    cli: &WatchArgs,
) -> ortho_config::OrthoResult<WatchArgs> {
    let selected = dir.join("selected.toml");
    let mut env = sandbox_env(dir);
    let selected_path = match source {
        "environment" => {
            env.insert("VK_CMDS_WATCH_TIMEOUT", "2m");
            env.insert(
                format!("VK_CMDS_WATCH_{}", field.to_ascii_uppercase()),
                "[true]",
            );
            None
        }
        "automatic" | "selected" => {
            let path = if source == "automatic" {
                dir.join(".vk.toml")
            } else {
                selected.clone()
            };
            crate::fs_access::write_string(
                path.as_std_path(),
                &format!("[cmds.watch]\n{field} = [true]\ntimeout = '2m'\n"),
            )
            .expect("write malformed watch setting");
            (source == "selected").then_some(selected.as_std_path())
        }
        _ => panic!("unknown test source: {source}"),
    };
    load_subcommand_args_with_env(cli, selected_path, Arc::new(env))
}

/// A typed merge must give every command-line-only field its default.
fn assert_excluded(merged: &WatchArgs, source: &str, field: &str) {
    assert_eq!(
        (
            merged.target.as_str(),
            merged.required,
            merged.expect_head.as_deref(),
            merged.follow_head,
            merged.json,
            merged.stream,
            merged.no_input,
        ),
        ("", false, None, false, false, false, false),
        "{source} {field}: typed merge must exclude every invocation field"
    );
}

/// Restoration copies argv fields while retaining the merged preference.
fn assert_restored(actual: &WatchArgs, cli: &WatchArgs, source: &str, field: &str) {
    assert_eq!(
        actual.target, cli.target,
        "{source} {field}: target comes from CLI"
    );
    assert_eq!(
        actual.required, cli.required,
        "{source} {field}: required comes from CLI"
    );
    assert_eq!(
        actual.expect_head, cli.expect_head,
        "{source} {field}: head comes from CLI"
    );
    assert_eq!(
        actual.follow_head, cli.follow_head,
        "{source} {field}: follow comes from CLI"
    );
    assert_eq!(
        actual.json, cli.json,
        "{source} {field}: json comes from CLI"
    );
    assert_eq!(
        actual.stream, cli.stream,
        "{source} {field}: stream comes from CLI"
    );
    assert_eq!(
        actual.no_input, cli.no_input,
        "{source} {field}: input comes from CLI"
    );
    assert_eq!(
        actual.timeout.as_deref(),
        Some("2m"),
        "{source} {field}: preserve preferences"
    );
}

#[rstest]
#[case::automatic_unset("automatic", false)]
#[case::automatic_set("automatic", true)]
#[case::selected_unset("selected", false)]
#[case::selected_set("selected", true)]
#[case::environment_unset("environment", false)]
#[case::environment_set("environment", true)]
fn malformed_invocation_settings_do_not_enter_the_typed_merge(
    #[case] source: &str,
    #[case] enabled: bool,
) {
    let sandbox = tempfile::tempdir().expect("create configuration sandbox");
    let sandbox_path = Utf8Path::from_path(sandbox.path()).expect("sandbox path is UTF-8");
    let cli = cli_arguments(enabled);
    for field in [
        "target",
        "required",
        "expect_head",
        "follow_head",
        "json",
        "stream",
        "no_input",
    ] {
        let merged = load_setting(source, field, sandbox_path, &cli)
            .unwrap_or_else(|error| panic!("{source} {field} must load: {error}"));
        assert_excluded(&merged, source, field);
        let actual = with_command_line_only_fields(merged, &cli);
        assert_restored(&actual, &cli, source, field);
    }
}
