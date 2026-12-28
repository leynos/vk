//! Tests for the agent context.
//!
//! The context is assembled from the parser, so these tests look for drift
//! where it can still occur: between the parser and the declarations, and
//! between the declarations and what the commands do.

use clap::{CommandFactory, Parser};
use ortho_config::agent_context::StdoutPurpose;
use ortho_config::{AgentCommand, AgentContext, AgentInput, InteractionMode, MutationEffect};
use rstest::{fixture, rstest};

use super::{ContextError, Declaration, agent_context, declarations};

#[path = "agent_context_tests/inputs.rs"]
mod inputs;
use crate::Cli;
use crate::cli_args::ContextArgs;
use crate::watch::diagnostic::DiagnosticClass;

/// The context of the real command tree.
#[fixture]
fn context_result() -> Result<AgentContext, ContextError> {
    agent_context(Cli::command(), &declarations())
}

/// The command called `name`; `vk` is the root command.
fn command<'a>(context: &'a AgentContext, name: &str) -> &'a AgentCommand {
    let is_named = |command: &&AgentCommand| command.path.last().map(String::as_str) == Some(name);
    let Some(described) = context.commands.iter().find(is_named) else {
        panic!("the context describes `{name}`");
    };
    described
}

/// The input called `name` of `command`.
fn input<'a>(command: &'a AgentCommand, name: &str) -> &'a AgentInput {
    let Some(described) = command.inputs.iter().find(|input| input.name == name) else {
        panic!("`{name}` is an input of {:?}", command.path);
    };
    described
}

/// The root command and the subcommands the parser has, without `help`.
fn parser_commands() -> Vec<String> {
    let mut root = Cli::command();
    root.build();
    std::iter::once(root.get_name().to_owned())
        .chain(
            root.get_subcommands()
                .map(|command| command.get_name().to_owned()),
        )
        .filter(|name| name != "help")
        .collect()
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn every_command_is_declared(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    let described: Vec<String> = context
        .commands
        .iter()
        .filter_map(|command| command.path.last().cloned())
        .collect();
    assert_eq!(
        described,
        parser_commands(),
        "the context describes exactly the commands the parser has, in order"
    );
    assert_eq!(
        (context.package.as_str(), context.kind.as_str()),
        ("vk", "vk.agent_context"),
        "the document names its package"
    );

    Ok(())
}

#[test]
fn a_command_that_declares_nothing_cannot_be_described() {
    let undeclared: Vec<Declaration> = declarations()
        .into_iter()
        .filter(|declaration| declaration.name != "watch")
        .collect();
    let error = agent_context(Cli::command(), &undeclared).expect_err("watch is undeclared");
    assert!(
        matches!(&error, ContextError::Undeclared(name) if name == "watch"),
        "a command is never described from nothing: {error}"
    );
}

#[test]
fn a_declaration_for_a_command_that_does_not_exist_is_refused() {
    let mut stale = declarations();
    let first = stale.first().cloned().expect("there are declarations");
    stale.push(Declaration {
        name: "removed",
        ..first
    });
    let error = agent_context(Cli::command(), &stale).expect_err("the declaration is stale");
    assert!(
        matches!(error, ContextError::Unknown("removed")),
        "a stale declaration is not ignored: {error}"
    );
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn options_of_the_root_command_are_described_where_they_are_accepted(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    let has_token = |name: &str| {
        command(&context, name)
            .inputs
            .iter()
            .any(|input| input.name == "github_token")
    };
    assert!(has_token("vk"), "the root command takes --github-token");
    assert!(
        !has_token("watch") && !has_token("pr"),
        "a subcommand does not take it after its own name"
    );
    let url = "https://github.com/o/r/pull/1";
    Cli::try_parse_from(["vk", "--github-token", "x", "pr", url])
        .expect("the option is accepted before the subcommand");
    Cli::try_parse_from(["vk", "pr", "--github-token", "x", url])
        .expect_err("and refused after it");

    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn hidden_and_built_in_arguments_are_not_inputs(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    for described in &context.commands {
        let names: Vec<&str> = described
            .inputs
            .iter()
            .map(|input| input.name.as_str())
            .collect();
        assert!(
            !names
                .iter()
                .any(|name| ["help", "version", "config_path"].contains(name)),
            "{:?} lists an argument that is not an input: {names:?}",
            described.path
        );
    }

    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn watch_declares_how_it_behaves_and_what_it_writes(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    let watch = command(&context, "watch");
    assert_eq!(
        (&watch.interaction_mode, &watch.mutation_effect),
        (&InteractionMode::NonInteractive, &MutationEffect::ReadOnly),
        "watch never prompts and changes nothing on GitHub"
    );
    assert_eq!(
        watch.output_modes,
        ["human", "json"],
        "watch has both framings"
    );
    assert!(
        watch.renderer.human.supported && watch.renderer.machine.supported,
        "both renderers are declared: {:?}",
        watch.renderer
    );
    let output = watch.output.as_ref().expect("watch declares its output");
    assert_eq!(
        (
            output.supports_json,
            output.stdout,
            output.stderr_diagnostics
        ),
        (Some(true), Some(StdoutPurpose::Data), Some(true)),
        "the result goes to stdout and diagnostics to stderr"
    );

    Ok(())
}

/// Every failure class the runtime reports.
///
/// The match has no wildcard, so a class added to the runtime does not
/// compile here until it is listed, and the comparison below then demands
/// its declaration.
fn every_diagnostic_class() -> Vec<DiagnosticClass> {
    use DiagnosticClass::{
        Authentication, Interrupted, ObservationUnavailable, Superseded, Timeout, Usage,
    };
    let all = vec![
        Usage,
        Authentication,
        Superseded,
        ObservationUnavailable,
        Timeout,
        Interrupted,
    ];
    for class in &all {
        match class {
            Usage
            | Authentication
            | Superseded
            | ObservationUnavailable
            | Timeout
            | Interrupted => {}
        }
    }
    all
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn the_exit_classes_of_watch_are_the_ones_it_exits_with(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    let output = command(&context, "watch")
        .output
        .as_ref()
        .expect("declared output");
    let mut declared: Vec<&str> = output
        .exit_classes
        .iter()
        .map(|class| class.name.as_str())
        .collect();
    declared.sort_unstable();
    let mut actual: Vec<&str> = every_diagnostic_class()
        .iter()
        .map(|class| class.as_str())
        .collect();
    actual.extend(["satisfied", "checks_failed"]);
    actual.sort_unstable();
    assert_eq!(declared, actual, "the declared classes are the runtime's");

    Ok(())
}

#[rstest]
#[case::root("vk")]
#[case::pr("pr")]
#[case::issue("issue")]
#[case::resolve("resolve")]
fn a_command_that_promises_no_machine_output_is_given_none(
    context_result: Result<AgentContext, ContextError>,
    #[case] name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    assert_human_output(&context, name);
    Ok(())
}

/// Check the decoded values independently of fixture setup.
fn assert_human_output(context: &AgentContext, name: &str) {
    let described = command(context, name);
    assert_eq!(described.output, None, "`{name}` makes no output claim");
    assert_eq!(
        described.output_modes,
        ["human"],
        "`{name}` writes for people"
    );
    assert!(
        !described.renderer.machine.supported,
        "`{name}` does not inherit a machine renderer from watch"
    );
    assert!(
        !described.inputs.iter().any(|input| input.name == "json"),
        "`{name}` has no --json to back such a claim"
    );
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn every_example_is_an_invocation_the_parser_accepts(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    let examples: Vec<&str> = context
        .commands
        .iter()
        .flat_map(|command| {
            command
                .examples
                .iter()
                .map(|example| example.command.as_str())
        })
        .collect();
    assert!(
        examples.len() >= 4,
        "watch and context have examples: {examples:?}"
    );
    for example in examples {
        let parsed = Cli::try_parse_from(example.split_whitespace());
        assert!(
            parsed.is_ok(),
            "`{example}` does not parse: {:?}",
            parsed.err()
        );
    }

    Ok(())
}

#[rstest]
#[case::compact(true, 1)]
#[case::indented(false, 100)]
fn the_document_is_json_in_either_layout(#[case] json: bool, #[case] at_least_lines: usize) {
    let mut out = Vec::new();
    crate::write_context(&ContextArgs { json }, &mut out).expect("the context is written");
    let text = String::from_utf8(out).expect("the document is UTF-8");
    let document: serde_json::Value = serde_json::from_str(&text).expect("the document is JSON");
    assert_eq!(
        document.pointer("/schema_version"),
        Some(&serde_json::json!("1")),
        "the document states its schema version"
    );
    let lines = text.lines().count();
    assert!(
        if json {
            lines == 1
        } else {
            lines >= at_least_lines
        },
        "unexpected layout: {lines} lines"
    );
    assert!(text.ends_with('\n'), "the document ends with a newline");
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
#[rstest]
fn reply_declares_its_remote_write(
    context_result: Result<AgentContext, ContextError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let context = context_result?;
    let reply = command(&context, "reply");
    assert_eq!(
        (&reply.interaction_mode, &reply.mutation_effect),
        (&InteractionMode::NonInteractive, &MutationEffect::Write),
        "reply can post a comment without prompting"
    );
    assert_eq!(
        reply.output_modes,
        ["human", "json"],
        "reply has both framings"
    );

    Ok(())
}
