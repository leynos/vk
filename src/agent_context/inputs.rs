//! Describe the inputs of a command from the grammar it is parsed with.
//!
//! The grammar says which operands and options exist, their types, and the
//! closed sets they accept. It cannot say what an optional setting falls
//! back to, because such an option stays absent until the configuration
//! layers are merged; that value is declared beside the command instead.

use std::any::TypeId;

use clap::{Arg, ArgAction, Command};
use ortho_config::AgentInput;

/// Arguments `clap` adds to every command; they are not inputs.
const BUILT_IN_ARGUMENTS: [&str; 2] = ["help", "version"];

/// Value name that marks an option as a duration such as `45m`.
const DURATION_VALUE_NAME: &str = "DURATION";

/// The value type of an input, as far as the grammar tells.
fn value_type(argument: &Arg) -> &'static str {
    let parsed = argument.get_value_parser().type_id();
    let is_number = parsed == TypeId::of::<u32>() || parsed == TypeId::of::<u64>();
    let is_duration = argument
        .get_value_names()
        .is_some_and(|names| names.iter().any(|name| name == DURATION_VALUE_NAME));
    match argument.get_action() {
        ArgAction::SetTrue | ArgAction::SetFalse => "bool",
        ArgAction::Count => "integer",
        _ if !argument.get_possible_values().is_empty() => "enum",
        _ if is_number => "integer",
        _ if is_duration => "duration",
        _ => "string",
    }
}

/// Describe one argument of the grammar, with the default `declared` for it
/// when the grammar has none. A positional operand has no long name; it is
/// never given an invented flag.
fn input(argument: &Arg, declared: &[(&str, &str)]) -> AgentInput {
    let name = argument.get_id().as_str();
    let declared_default = declared
        .iter()
        .find(|(input, _)| *input == name)
        .map(|(_, value)| (*value).to_owned());
    let defaults: Vec<String> = argument
        .get_default_values()
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .chain(declared_default)
        .collect();
    AgentInput {
        name: argument.get_id().to_string(),
        long: argument.get_long().map(str::to_owned),
        value_type: Some(value_type(argument).to_owned()),
        required: argument.is_required_set(),
        default: (!defaults.is_empty()).then(|| defaults.join(",")),
        enum_values: argument
            .get_possible_values()
            .iter()
            .filter(|value| !value.is_hide_set())
            .map(|value| value.get_name().to_owned())
            .collect(),
    }
}

/// The inputs `command` itself accepts. Options of the root command are
/// its own inputs, not those of a subcommand: they are given before it.
pub(super) fn inputs(command: &Command, defaults: &[(&str, &str)]) -> Vec<AgentInput> {
    let is_input = |argument: &&Arg| {
        let name = argument.get_id().as_str();
        !argument.is_hide_set() && !BUILT_IN_ARGUMENTS.contains(&name)
    };
    command
        .get_arguments()
        .filter(is_input)
        .map(|argument| input(argument, defaults))
        .collect()
}
