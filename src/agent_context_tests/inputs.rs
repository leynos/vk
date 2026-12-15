//! Tests for how the agent context describes what a command accepts.

use clap::{CommandFactory, Parser};
use ortho_config::AgentContext;
use rstest::rstest;

use super::{command, context, input};
use crate::agent_context::{ContextError, Declaration, agent_context, declarations};
use crate::watch::plan::WatchPlan;
use crate::{Cli, Commands};

#[rstest]
fn the_watch_target_is_a_positional_operand_never_a_flag(context: AgentContext) {
    let target = input(command(&context, "watch"), "target");
    assert_eq!(
        (target.long.as_deref(), target.required),
        (None, true),
        "the target is a required operand without a flag name"
    );
}

#[rstest]
#[case::transport("transport", &["auto", "sse", "poll"])]
#[case::color("color", &["auto", "always", "never"])]
fn closed_sets_list_the_values_the_parser_accepts(
    context: AgentContext,
    #[case] name: &str,
    #[case] values: &[&str],
) {
    let described = input(command(&context, "watch"), name);
    assert_eq!(
        (
            described.value_type.as_deref(),
            described.enum_values.as_slice()
        ),
        (
            Some("enum"),
            values
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
                .as_slice()
        ),
        "unexpected description of --{name}"
    );
}

#[rstest]
#[case::required("required", "bool")]
#[case::json("json", "bool")]
#[case::timeout("timeout", "duration")]
#[case::limit("limit", "integer")]
#[case::expect_head("expect_head", "string")]
fn options_are_described_with_their_flag_and_type(
    context: AgentContext,
    #[case] name: &str,
    #[case] value_type: &str,
) {
    let described = input(command(&context, "watch"), name);
    assert_eq!(
        (
            described.long.as_deref(),
            described.value_type.as_deref(),
            described.required
        ),
        (
            Some(name.replace('_', "-").as_str()),
            Some(value_type),
            false
        ),
        "unexpected description of --{name}"
    );
}

#[rstest]
#[case::http_timeout("http_timeout")]
#[case::connect_timeout("connect_timeout")]
fn the_root_timeouts_are_described_as_integers(context: AgentContext, #[case] name: &str) {
    assert_eq!(
        input(command(&context, "vk"), name).value_type.as_deref(),
        Some("integer"),
        "--{name} takes a whole number of seconds"
    );
}

/// The plan `vk watch` makes of `arguments`.
fn watch_plan(arguments: &[String]) -> WatchPlan {
    let cli = Cli::try_parse_from(arguments).expect("the arguments parse");
    let Commands::Watch(watch) = cli.command else {
        panic!("the arguments name the watch command");
    };
    WatchPlan::from_args(&watch, false).expect("the arguments are valid")
}

#[rstest]
fn the_defaults_described_for_watch_are_the_ones_it_applies(context: AgentContext) {
    let bare: Vec<String> = ["vk", "watch", "https://github.com/leynos/vk/pull/7"]
        .map(str::to_owned)
        .into();
    let described: Vec<(&str, &str)> = command(&context, "watch")
        .inputs
        .iter()
        .filter(|input| input.value_type.as_deref() != Some("bool"))
        .filter_map(|input| Some((input.long.as_deref()?, input.default.as_deref()?)))
        .collect();
    assert_eq!(
        described,
        [
            ("transport", "auto"),
            ("timeout", "45m"),
            ("limit", "50"),
            ("color", "auto")
        ],
        "every option that has an effective default states it"
    );
    let explicit = described
        .iter()
        .flat_map(|(long, default)| [format!("--{long}"), (*default).to_owned()]);
    let spelled_out: Vec<String> = bare.iter().cloned().chain(explicit).collect();
    assert_eq!(
        watch_plan(&spelled_out),
        watch_plan(&bare),
        "giving each described default changes nothing"
    );
}

#[test]
fn a_default_for_an_option_that_does_not_exist_is_refused() {
    let stale: Vec<Declaration> = declarations()
        .into_iter()
        .map(|declaration| Declaration {
            defaults: &[("removed", "1")],
            ..declaration
        })
        .collect();
    let error = agent_context(Cli::command(), &stale).expect_err("the default is stale");
    assert!(
        matches!(
            error,
            ContextError::UnknownInput {
                input: "removed",
                ..
            }
        ),
        "a stale default is not ignored: {error}"
    );
}
