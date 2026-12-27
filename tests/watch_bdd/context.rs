//! Steps and scenarios for the agent context.

use std::cell::RefCell;

use rstest_bdd_macros::{scenario, then};
use serde_json::{Value, json};

use super::state::World;
use super::world;

/// The command description an earlier step selected.
fn described(world: &World) -> &Value {
    let Some(description) = world.described.as_ref() else {
        panic!("a step selected a command from the context first");
    };
    description
}

/// The inputs of a described command.
fn inputs(description: &Value) -> Vec<Value> {
    description
        .pointer("/inputs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[then("the context describes the command {command:string}")]
fn context_describes_command(world: &RefCell<World>, command: &str) {
    let document: Value = serde_json::from_str(&world.borrow().last_run().stdout)
        .expect("stdout is one JSON document");
    let is_named = |entry: &&Value| entry.pointer("/path/1") == Some(&json!(command));
    let found = document
        .pointer("/commands")
        .and_then(Value::as_array)
        .and_then(|commands| commands.iter().find(is_named));
    let Some(description) = found else {
        panic!("the context describes `{command}`: {document}");
    };
    world.borrow_mut().described = Some(description.clone());
}

#[then("it takes the operand {name:string}")]
fn command_takes_operand(world: &RefCell<World>, name: &str) {
    let scenario = world.borrow();
    let description = described(&scenario);
    let found = inputs(description)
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

#[then("it has no option {long:string}")]
fn command_has_no_option(world: &RefCell<World>, long: &str) {
    let scenario = world.borrow();
    let description = described(&scenario);
    assert!(
        !inputs(description)
            .iter()
            .any(|input| input.pointer("/long") == Some(&json!(long))),
        "no flag is invented for an operand: {description}"
    );
}

#[then("it writes the output modes {modes:string}")]
fn command_writes_modes(world: &RefCell<World>, modes: &str) {
    let scenario = world.borrow();
    let description = described(&scenario);
    let expected: Vec<&str> = modes.split(", ").collect();
    assert_eq!(
        description.pointer("/output_modes"),
        Some(&json!(expected)),
        "unexpected output modes: {description}"
    );
}

#[then("it is promised no machine output")]
fn command_is_promised_no_machine_output(world: &RefCell<World>) {
    let scenario = world.borrow();
    let description = described(&scenario);
    assert_eq!(
        description.pointer("/output"),
        None,
        "a command that promises nothing is given nothing: {description}"
    );
}

#[scenario(
    path = "tests/features/context.feature",
    name = "The watch command is described with its real operand"
)]
fn the_watch_command_is_described_with_its_real_operand(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/context.feature",
    name = "A command that promises no machine output is given none"
)]
fn a_command_that_promises_no_machine_output_is_given_none(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}
