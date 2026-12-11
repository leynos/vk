//! Composition entry point for the `watch` sub-command.
//!
//! This is the boundary where merged configuration, validated arguments, and
//! the process's streams meet. It also frames failures that happen before
//! ordinary dispatch — argument parsing and configuration loading — so that a
//! caller who asked for `--json` receives a diagnostic document for them too.

use std::io::Write;
use std::path::Path;

use clap::error::{ContextKind, ContextValue, ErrorKind};

use super::diagnostic::{Diagnostic, DiagnosticClass};
use super::early_mode::EarlyMode;
use super::output::write_diagnostic;
use super::plan::{OutputMode, WatchPlan};
use super::sanitize::for_display;
use crate::VkError;
use crate::cli_args::WatchArgs;
use crate::config_loader;

/// Machine-safe message for any configuration failure.
///
/// A parser error can quote the offending line, and the global configuration
/// may hold a personal token, so the document names no file content.
const CONFIGURATION_MESSAGE: &str =
    "configuration could not be loaded; run without --json for details";

/// Inputs gathered by the binary for one `watch` invocation.
pub(crate) struct Invocation<'a> {
    /// Arguments parsed from the command line.
    pub(crate) cli: WatchArgs,
    /// Explicitly selected configuration file, if any.
    pub(crate) selected_config: Option<&'a Path>,
    /// Whether `--github-token` was given on the command line.
    pub(crate) has_cli_personal_token: bool,
}

/// Run `watch` and return the process exit code.
pub(crate) fn run(invocation: &Invocation<'_>, stderr: &mut dyn Write) -> u8 {
    let mode = OutputMode::from_json_flag(invocation.cli.json);
    let diagnostic = match prepare(invocation) {
        Ok(_plan) => observer_unavailable(),
        Err(diagnostic) => diagnostic,
    };
    report(mode, &diagnostic, stderr)
}

/// Merge configuration and validate the invocation.
fn prepare(invocation: &Invocation<'_>) -> Result<WatchPlan, Diagnostic> {
    let merged = config_loader::load_subcommand_args(&invocation.cli, invocation.selected_config)
        .map_err(|error| configuration_diagnostic(&error.to_string()))?;
    let args = with_command_line_only_fields(merged, &invocation.cli);
    WatchPlan::from_args(&args, invocation.has_cli_personal_token).map_err(Diagnostic::from)
}

/// Restore the fields that only the command line may set.
///
/// The target, the framing flags, and the expected head describe this
/// invocation; a configuration file or environment variable must not change
/// them, least of all the framing that was already decided from `argv`.
fn with_command_line_only_fields(merged: WatchArgs, cli: &WatchArgs) -> WatchArgs {
    WatchArgs {
        target: cli.target.clone(),
        expect_head: cli.expect_head.clone(),
        json: cli.json,
        no_input: cli.no_input,
        ..merged
    }
}

/// Interim outcome until the observer lands in the next `EP-M1` commit.
fn observer_unavailable() -> Diagnostic {
    Diagnostic::new(
        DiagnosticClass::ObservationUnavailable,
        "observer_unavailable",
        "this build validates watch invocations but cannot observe CI yet",
    )
}

/// Build the diagnostic for a configuration failure.
fn configuration_diagnostic(detail: &str) -> Diagnostic {
    Diagnostic::usage("invalid_configuration", CONFIGURATION_MESSAGE).with_human_detail(detail)
}

/// Write `diagnostic` and return its exit code.
fn report(mode: OutputMode, diagnostic: &Diagnostic, stderr: &mut dyn Write) -> u8 {
    // A failed write to stderr leaves nowhere to report it; the exit code
    // still classifies the outcome.
    if let Err(error) = write_diagnostic(mode, diagnostic, stderr) {
        tracing::debug!(kind = ?error.kind(), "could not write watch diagnostic");
    }
    diagnostic.class.exit_code()
}

/// Frame a configuration failure that occurred before dispatch.
///
/// Returns the exit code to use.
pub(crate) fn startup_failure_exit(mode: EarlyMode, error: &VkError, stderr: &mut dyn Write) -> u8 {
    let diagnostic = configuration_diagnostic(&error.to_string());
    report(
        OutputMode::from_json_flag(mode.wants_json),
        &diagnostic,
        stderr,
    )
}

/// Frame an argument-parsing failure when machine output was requested.
///
/// Returns `None` when `clap` should report the error itself: for human
/// invocations, for other sub-commands, and for help or version output.
pub(crate) fn parse_failure_exit(
    mode: EarlyMode,
    error: &clap::Error,
    stderr: &mut dyn Write,
) -> Option<u8> {
    let is_machine_failure = mode.is_watch && mode.wants_json && error.use_stderr();
    is_machine_failure.then(|| report(OutputMode::Json, &parse_diagnostic(error), stderr))
}

/// Translate a `clap` error without echoing the rejected value.
fn parse_diagnostic(error: &clap::Error) -> Diagnostic {
    let (code, summary) = match error.kind() {
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => ("invalid_value", "invalid value"),
        ErrorKind::UnknownArgument => ("unknown_argument", "unknown argument"),
        ErrorKind::ArgumentConflict => ("argument_conflict", "conflicting arguments"),
        ErrorKind::MissingRequiredArgument => {
            ("missing_required_argument", "missing required argument")
        }
        ErrorKind::NoEquals | ErrorKind::TooFewValues | ErrorKind::WrongNumberOfValues => {
            ("missing_value", "an option is missing its value")
        }
        _ => ("invalid_usage", "invalid command line"),
    };
    let message = match error.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(argument)) => format!("{summary}: {}", for_display(argument)),
        Some(ContextValue::Strings(arguments)) => {
            format!("{summary}: {}", for_display(&arguments.join(", ")))
        }
        _ => summary.to_owned(),
    };
    let accepted = match error.get(ContextKind::ValidValue) {
        Some(ContextValue::Strings(values)) => values.clone(),
        _ => Vec::new(),
    };
    Diagnostic::usage(code, message).with_accepted(accepted)
}
