//! Tests for how the agent context describes what a command accepts.

use clap::{CommandFactory, Parser};
use ortho_config::{AgentContext, AgentInput};
use rstest::rstest;

use super::{command, context_result, input};
use crate::agent_context::{ContextError, Declaration, agent_context, declarations};
use crate::watch::plan::WatchPlan;
use crate::{Cli, Commands};

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn the_watch_target_is_a_positional_operand_never_a_flag(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    let target = input(command(&context, "watch"), "target");
    assert_eq!(
        (target.long.as_deref(), target.required),
        (None, true),
        "the target is a required operand without a flag name"
    );

    Ok(())
}

/// Expected metadata for a closed set or a scalar flag.
#[derive(Clone, Copy)]
enum ExpectedInput {
    Choices(&'static [&'static str]),
    Scalar(&'static str),
}

#[rstest]
#[case::transport("transport", ExpectedInput::Choices(&["auto", "sse", "poll"]))]
#[case::color("color", ExpectedInput::Choices(&["auto", "always", "never"]))]
#[case::required("required", ExpectedInput::Scalar("bool"))]
#[case::json("json", ExpectedInput::Scalar("bool"))]
#[case::timeout("timeout", ExpectedInput::Scalar("duration"))]
#[case::limit("limit", ExpectedInput::Scalar("integer"))]
#[case::expect_head("expect_head", ExpectedInput::Scalar("string"))]
fn watch_inputs_describe_the_parser_contract(
    context_result: Result<AgentContext, ContextError>,
    #[case] name: &str,
    #[case] expected: ExpectedInput,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    let described = input(command(&context, "watch"), name);
    assert_watch_input(described, expected);
    Ok(())
}

/// Check the declared type along with the data specific to that type.
fn assert_watch_input(described: &AgentInput, expected: ExpectedInput) {
    let name = &described.name;
    let expected_type = match expected {
        ExpectedInput::Choices(values) => {
            assert_eq!(
                described.enum_values.as_slice(),
                values,
                "choices for --{name}"
            );
            "enum"
        }
        ExpectedInput::Scalar(kind) => {
            assert_eq!(
                described.long.as_deref(),
                Some(name.replace('_', "-").as_str()),
                "long flag for {name}"
            );
            assert!(!described.required, "--{name} must be optional");
            kind
        }
    };
    assert_eq!(
        described.value_type.as_deref(),
        Some(expected_type),
        "type of --{name}"
    );
}

#[rstest]
#[case::http_timeout("http_timeout")]
#[case::connect_timeout("connect_timeout")]
fn the_root_timeouts_are_described_as_integers(
    context_result: Result<AgentContext, ContextError>,
    #[case] name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    assert_integer_timeout(input(command(&context, "vk"), name));
    Ok(())
}

/// Check the decoded values independently of fixture setup.
fn assert_integer_timeout(described: &AgentInput) {
    assert_eq!(
        described.value_type.as_deref(),
        Some("integer"),
        "--{} takes a whole number of seconds",
        described.name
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

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn the_defaults_described_for_watch_are_the_ones_it_applies(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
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

    Ok(())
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
