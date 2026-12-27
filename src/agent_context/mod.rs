//! The agent context: a machine-readable description of `vk`'s commands.
//!
//! `vk context --json` tells an agent which commands exist, what each
//! accepts, and what each promises about its output. Two sources are joined
//! and neither is repeated by hand:
//!
//! - the inputs of a command come from the `clap` grammar the binary parses
//!   with, so an operand or option cannot be described that the parser does
//!   not accept;
//! - the behaviour, renderer, and output claims come from the `OrthoConfig`
//!   metadata declared beside each argument struct.
//!
//! A command with no declared claim gets none: a machine-output promise is
//! never inherited from another command.
//!
//! This module is an interim adapter. `OrthoConfig` 0.12 supplies the
//! document types and the per-command metadata but not their assembly, nor
//! positional operands; it is to be replaced when a release that generates
//! the whole document is adopted (`docs/vk-watch-design.md` §9).

use clap::Command;
use ortho_config::agent_context::{OutputContract, StdoutPurpose};
use ortho_config::docs::{DocMetadata, OrthoConfigDocs};
use ortho_config::{
    AgentCommand, AgentContext, AgentExample, InteractionMode, MutationEffect, RendererContract,
    RendererRecord,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use thiserror::Error;

use crate::cli_args::{GlobalArgs, IssueArgs, PrArgs, ReplyArgs, ResolveArgs, WatchArgs};

mod inputs;
use inputs::inputs;

/// Name of the package and of its binary.
const PACKAGE: &str = "vk";
/// Name of the command that writes the context.
pub(crate) const CONTEXT_COMMAND: &str = "context";

/// Why the context could not be assembled.
#[derive(Debug, Error)]
pub(crate) enum ContextError {
    /// The parser has a command that declares nothing about itself.
    #[error("the command `{0}` has no declaration for the agent context")]
    Undeclared(String),
    /// A declaration names a command the parser does not have.
    #[error("the agent context declares a command `{0}` that does not exist")]
    Unknown(&'static str),
    /// A declaration gives a default to an input the command does not have.
    #[error("the agent context declares a default for `{input}`, which `{command}` does not take")]
    UnknownInput {
        /// Command the declaration is for.
        command: &'static str,
        /// Input that does not exist.
        input: &'static str,
    },
    /// Declared metadata is not in a form the context document can carry.
    #[error("the declared metadata of `{command}` cannot be described: {source}")]
    Metadata {
        /// Command whose metadata failed.
        command: String,
        /// What was wrong with it.
        #[source]
        source: serde_json::Error,
    },
}

/// What a command declares about itself beyond its grammar.
#[derive(Debug, Clone)]
pub(crate) struct Declaration {
    /// Name of the subcommand.
    pub(crate) name: &'static str,
    /// Metadata declared on its argument struct.
    pub(crate) metadata: DocMetadata,
    /// Invocations that show how the command is used.
    pub(crate) examples: &'static [(&'static str, &'static str)],
    /// The value the command gives an input, by name, when neither the
    /// command line nor configuration sets it. The grammar cannot say:
    /// such an option is absent until the configuration layers are merged.
    pub(crate) defaults: &'static [(&'static str, &'static str)],
}

impl Declaration {
    /// A declaration of the metadata on `T`, with no examples.
    fn of<T: OrthoConfigDocs>(name: &'static str) -> Self {
        Self {
            name,
            metadata: T::get_doc_metadata(),
            examples: &[],
            defaults: &[],
        }
    }
}

/// What each command of `vk` declares.
///
/// A command added to the parser must be added here, or the context cannot
/// be assembled; `every_command_is_declared` fails first.
pub(crate) fn declarations() -> Vec<Declaration> {
    vec![
        // The root command: the options given before a subcommand.
        Declaration::of::<GlobalArgs>(PACKAGE),
        Declaration::of::<PrArgs>("pr"),
        Declaration::of::<IssueArgs>("issue"),
        Declaration::of::<ResolveArgs>("resolve"),
        Declaration {
            defaults: &[("timeout", "60s")],
            ..Declaration::of::<ReplyArgs>("reply")
        },
        Declaration {
            examples: &[
                (
                    "vk watch --json https://github.com/OWNER/REPO/pull/123",
                    "json",
                ),
                (
                    "vk watch --required --json --timeout 30m https://github.com/OWNER/REPO/pull/123",
                    "json",
                ),
                (
                    "vk watch https://github.com/OWNER/REPO/actions/runs/456",
                    "human",
                ),
            ],
            defaults: &[
                ("transport", "auto"),
                ("timeout", "45m"),
                ("limit", "50"),
                ("color", "auto"),
            ],
            ..Declaration::of::<WatchArgs>("watch")
        },
    ]
}

/// Remove nulls, so that an absent claim reads as absent to a type whose
/// fields have defaults rather than options.
fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(members) => Value::Object(
            members
                .into_iter()
                .filter(|(_, member)| !member.is_null())
                .map(|(name, member)| (name, without_nulls(member)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(without_nulls).collect()),
        other => other,
    }
}

/// Carry a declared value over to the context document's type for it.
///
/// The documentation metadata and the agent context are separate type
/// families in `OrthoConfig` that spell their values identically; going
/// through their shared serialized form keeps this adapter from restating
/// every field and variant.
fn carried<T: Serialize, U: DeserializeOwned + Default>(
    declared: Option<&T>,
) -> serde_json::Result<U> {
    let Some(declaration) = declared else {
        return Ok(U::default());
    };
    let value = without_nulls(serde_json::to_value(declaration)?);
    if value.is_null() {
        return Ok(U::default());
    }
    serde_json::from_value(value)
}

/// The renderer contract `metadata` declares, or the default one.
fn renderer(metadata: &DocMetadata) -> serde_json::Result<RendererContract> {
    let fallback = RendererContract::default();
    let Some(declared) = metadata.renderer.as_ref() else {
        return Ok(fallback);
    };
    let record = |candidate: Option<&_>, default_record: RendererRecord| {
        candidate.map_or(Ok(default_record), |record| carried(Some(record)))
    };
    Ok(RendererContract {
        human: record(declared.human.as_ref(), fallback.human)?,
        machine: record(declared.machine.as_ref(), fallback.machine)?,
    })
}

/// The output modes a command with this `output` claim supports.
fn output_modes(output: Option<&OutputContract>) -> Vec<String> {
    let supports_json = output.and_then(|preferences| preferences.supports_json) == Some(true);
    let modes: &[&str] = if supports_json {
        &["human", "json"]
    } else {
        &["human"]
    };
    modes.iter().map(|mode| (*mode).to_owned()).collect()
}

/// The invocation path of `command`: the binary, then the subcommand.
fn path(command: &Command) -> Vec<String> {
    let name = command.get_name();
    if name == PACKAGE {
        vec![PACKAGE.to_owned()]
    } else {
        vec![PACKAGE.to_owned(), name.to_owned()]
    }
}

/// Describe `command` from its grammar and its `declaration`.
fn describe(command: &Command, declaration: &Declaration) -> serde_json::Result<AgentCommand> {
    let metadata = &declaration.metadata;
    let behaviour = metadata.behaviour.as_ref();
    let output: Option<OutputContract> = match metadata.output.as_ref() {
        Some(declared) => Some(carried(Some(declared))?),
        None => None,
    };
    Ok(AgentCommand {
        path: path(command),
        summary: command.get_about().map(ToString::to_string),
        canonical_verb: None,
        inputs: inputs(command, declaration.defaults),
        output_modes: output_modes(output.as_ref()),
        interaction_mode: carried(behaviour.and_then(|declared| declared.interaction.as_ref()))?,
        mutation_effect: carried(behaviour.and_then(|declared| declared.mutation.as_ref()))?,
        bypass_flag: behaviour.and_then(|declared| declared.bypass.clone()),
        dry_run_flag: behaviour.and_then(|declared| declared.dry_run.clone()),
        async_submission: None,
        delivery_route: None,
        pagination: None,
        examples: declaration
            .examples
            .iter()
            .map(|(example_command, mode)| AgentExample {
                command: (*example_command).to_owned(),
                output_mode: Some((*mode).to_owned()),
            })
            .collect(),
        renderer: renderer(metadata)?,
        output,
    })
}

/// Describe the context command itself: it reads nothing but its own
/// grammar and writes one JSON document.
fn describe_context(command: &Command) -> AgentCommand {
    AgentCommand {
        path: path(command),
        summary: command.get_about().map(ToString::to_string),
        canonical_verb: None,
        inputs: inputs(command, &[]),
        output_modes: vec!["json".to_owned()],
        interaction_mode: InteractionMode::NonInteractive,
        mutation_effect: MutationEffect::ReadOnly,
        bypass_flag: None,
        dry_run_flag: None,
        async_submission: None,
        delivery_route: None,
        pagination: None,
        examples: vec![AgentExample {
            command: "vk context --json".to_owned(),
            output_mode: Some("json".to_owned()),
        }],
        renderer: RendererContract::default(),
        output: Some(OutputContract {
            supports_json: Some(true),
            stdout: Some(StdoutPurpose::Data),
            stderr_diagnostics: Some(false),
            exit_classes: Vec::new(),
        }),
    }
}

/// Assemble the agent context of the command tree under `root`.
///
/// The root command and every subcommand must have one of `declarations`,
/// apart from the context command, and every declaration must name one of
/// them; the two cannot drift apart silently.
///
/// # Errors
///
/// Returns a [`ContextError`] when a command and its declaration do not
/// pair up, or when declared metadata cannot be carried into the document.
///
/// # Examples
///
/// ```ignore
/// let context = agent_context(Cli::command(), &declarations())?;
/// assert_eq!(context.package, "vk");
/// ```
pub(crate) fn agent_context(
    mut root: Command,
    declarations: &[Declaration],
) -> Result<AgentContext, ContextError> {
    // Building finishes the grammar as parsing does, so that what is
    // described is what the parser holds.
    root.build();
    let declared = |name: &str| {
        declarations
            .iter()
            .find(|declaration| declaration.name == name)
    };
    let is_command = |name: &str| name == PACKAGE || root.find_subcommand(name).is_some();
    if let Some(stale) = declarations
        .iter()
        .find(|declaration| !is_command(declaration.name))
    {
        return Err(ContextError::Unknown(stale.name));
    }
    let mut context = AgentContext::new(PACKAGE);
    let subcommands = root
        .get_subcommands()
        .filter(|command| command.get_name() != "help");
    for command in std::iter::once(&root).chain(subcommands) {
        let name = command.get_name();
        if name == CONTEXT_COMMAND {
            context.commands.push(describe_context(command));
            continue;
        }
        let declaration =
            declared(name).ok_or_else(|| ContextError::Undeclared(name.to_owned()))?;
        let has_input = |input: &str| {
            command
                .get_arguments()
                .any(|argument| argument.get_id() == input)
        };
        if let Some((input, _)) = declaration
            .defaults
            .iter()
            .find(|(input, _)| !has_input(input))
        {
            return Err(ContextError::UnknownInput {
                command: declaration.name,
                input,
            });
        }
        let described =
            describe(command, declaration).map_err(|source| ContextError::Metadata {
                command: name.to_owned(),
                source,
            })?;
        context.commands.push(described);
    }
    Ok(context)
}

#[cfg(test)]
#[path = "../agent_context_tests.rs"]
mod tests;

/// Write the agent context of this binary's command tree to `out`.
pub(crate) fn write_context(
    arguments: &crate::cli_args::ContextArgs,
    out: &mut dyn std::io::Write,
) -> Result<(), crate::VkError> {
    use clap::CommandFactory;
    let context = agent_context(crate::Cli::command(), &declarations())
        .map_err(|error| crate::VkError::BadResponse(error.to_string().into_boxed_str()))?;
    let document = if arguments.json {
        serde_json::to_string(&context)
    } else {
        serde_json::to_string_pretty(&context)
    }
    .map_err(|error| crate::VkError::BadResponse(error.to_string().into_boxed_str()))?;
    writeln!(out, "{document}").map_err(|error| crate::VkError::Io(Box::new(error)))
}
