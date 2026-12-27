//! Process-level tests for `vk context`.
//!
//! The context is a promise about the executable, so these tests ask the
//! executable itself whether what it describes is what it accepts.

use insta::assert_snapshot;
use rstest::rstest;
use serde_json::Value;

use super::sandbox;
use super::watch_support::{WatchSandbox, field};

/// The context document the binary writes.
fn context(sandbox: &WatchSandbox) -> Value {
    let run = sandbox.run(&["context", "--json"]);
    assert_eq!(run.code, 0, "describing the commands succeeds: {run:?}");
    assert_eq!(run.stderr, "", "nothing is written to stderr");
    run.stdout_document()
}

/// The description of the command called `name`.
fn command<'a>(document: &'a Value, name: &str) -> &'a Value {
    let is_named = |entry: &&Value| entry.pointer("/path/1").and_then(Value::as_str) == Some(name);
    let found = field(document, "commands")
        .as_array()
        .and_then(|commands| commands.iter().find(is_named));
    let Some(description) = found else {
        panic!("the context describes `{name}`: {document}");
    };
    description
}

#[rstest]
fn the_context_is_one_json_document(sandbox: WatchSandbox) {
    let document = context(&sandbox);
    assert_eq!(
        (field(&document, "kind"), field(&document, "schema_version")),
        (&Value::from("vk.agent_context"), &Value::from("1")),
        "unexpected document: {document}"
    );
    let pretty = serde_json::to_string_pretty(command(&document, "watch"))
        .expect("the description re-serializes");
    assert_snapshot!("context_watch_command", pretty);
}

#[rstest]
fn every_option_the_context_lists_for_watch_is_one_the_binary_documents(sandbox: WatchSandbox) {
    let document = context(&sandbox);
    let help = sandbox.run(&["watch", "--help"]);
    assert_eq!(help.code, 0, "help is printed: {help:?}");
    let inputs = field(command(&document, "watch"), "inputs")
        .as_array()
        .expect("watch has inputs");
    let longs: Vec<&str> = inputs
        .iter()
        .filter_map(|input| input.pointer("/long").and_then(Value::as_str))
        .collect();
    assert!(longs.len() >= 10, "watch has many options: {longs:?}");
    for long in longs {
        assert!(
            help.stdout.contains(&format!("--{long}")),
            "the context lists --{long}, which the help does not: {}",
            help.stdout
        );
    }
}

#[rstest]
fn the_context_needs_no_configuration(mut sandbox: WatchSandbox) {
    sandbox.set_env("VK_CONFIG_PATH", "/nonexistent/vk/config.toml");

    let run = sandbox.run(&["context"]);

    assert_eq!(
        run.code, 0,
        "a missing configuration file is no obstacle: {run:?}"
    );
    assert!(
        run.stdout.lines().count() > 100,
        "without --json the document is indented"
    );
    let document: Value = serde_json::from_str(&run.stdout).expect("stdout is JSON");
    assert_eq!(field(&document, "package"), "vk", "unexpected document");
}

#[rstest]
fn readme_lists_the_commands_reported_by_context(sandbox: WatchSandbox) {
    let document = context(&sandbox);
    let mut reported: Vec<_> = field(&document, "commands")
        .as_array()
        .expect("context has a command array")
        .iter()
        .filter_map(|entry| entry.pointer("/path/1").and_then(Value::as_str))
        .collect();
    let mut documented: Vec<_> = include_str!("../../README.md")
        .split_once("<!-- commands -->")
        .expect("README marks its command list")
        .1
        .split_once("<!-- /commands -->")
        .expect("README closes its command list")
        .0
        .lines()
        .filter_map(|line| line.strip_prefix("- `")?.split_once('`').map(|pair| pair.0))
        .collect();
    reported.sort_unstable();
    documented.sort_unstable();
    assert_eq!(documented, reported, "README must list every command once");
}
