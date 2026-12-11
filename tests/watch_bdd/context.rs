//! Steps and scenarios for the agent context.

use std::cell::RefCell;

use rstest_bdd_macros::{scenario, then};
use serde_json::{Value, json};

use super::state::World;
use super::world;

/// The description of `command` in the context the last run wrote.
fn described(world: &World, command: &str) -> Value {
    let document: Value =
        serde_json::from_str(&world.last_run().stdout).expect("stdout is one JSON document");
    let is_named = |entry: &&Value| entry.pointer("/path/1") == Some(&json!(command));
    let found = document
        .pointer("/commands")
        .and_then(Value::as_array)
        .and_then(|commands| commands.iter().find(is_named));
    let Some(description) = found else {
        panic!("the context describes `{command}`: {document}");
    };
    description.clone()
}

/// The inputs of a described command.
fn inputs(description: &Value) -> Vec<Value> {
    description
        .pointer("/inputs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[then("the context describes {command:string} with the operand {name:string}")]
fn context_describes_operand(world: &RefCell<World>, command: &str, name: &str) {
    let description = described(&world.borrow(), command);
    let found = inputs(&description)
        .into_iter()
        .find(|input| input.pointer("/name") == Some(&json!(name)));
    let Some(operand) = found else {
        panic!("`{name}` is an input: {description}");
    };
    assert_eq!(
        (operand.pointer("/long"), operand.pointer("/required")),
        (Some(&Value::Null), Some(&json!(true))),
        "an operand is required and has no flag: {operand}"
    );
}

#[then("the context gives {command:string} no option {long:string}")]
fn context_has_no_option(world: &RefCell<World>, command: &str, long: &str) {
    let description = described(&world.borrow(), command);
    assert!(
        !inputs(&description)
            .iter()
            .any(|input| input.pointer("/long") == Some(&json!(long))),
        "no flag is invented for an operand: {description}"
    );
}

#[then("the context says {command:string} writes {first:string} and {second:string}")]
fn context_names_two_modes(world: &RefCell<World>, command: &str, first: &str, second: &str) {
    let description = described(&world.borrow(), command);
    assert_eq!(
        description.pointer("/output_modes"),
        Some(&json!([first, second])),
        "unexpected output modes: {description}"
    );
}

#[then("the context says {command:string} writes only {mode:string}")]
fn context_names_one_mode(world: &RefCell<World>, command: &str, mode: &str) {
    let description = described(&world.borrow(), command);
    assert_eq!(
        (
            description.pointer("/output_modes"),
            description.pointer("/output")
        ),
        (Some(&json!([mode])), None),
        "a command that promises nothing is given nothing: {description}"
    );
}

#[scenario(
    path = "tests/features/context.feature",
    name = "The watch command is described with its real operand"
)]
fn the_watch_command_is_described_with_its_real_operand(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/context.feature",
    name = "A command that promises no machine output is given none"
)]
fn a_command_that_promises_no_machine_output_is_given_none(world: RefCell<World>) {
    drop(world);
}
