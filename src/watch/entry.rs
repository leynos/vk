//! Composition entry point for the `watch` sub-command.
//!
//! This is the boundary where merged configuration, validated arguments, and
//! the process's streams meet. It also frames failures that happen before
//! ordinary dispatch — argument parsing and configuration loading — so that a
//! caller who asked for `--json` receives a diagnostic document for them too.

use std::io::Write;
use std::path::Path;
use std::pin::pin;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use ortho_config::EnvSource;

use super::api::{ApiClient, RequestCounts};
use super::auth::{LocalKeyProvider, load_signing_key};
use super::budget::{FileBudget, LedgerStore};
use super::clock::SystemClock;
use super::diagnostic::{Diagnostic, DiagnosticClass};
use super::host_config;
use super::http::HyperHttp;
use super::output::human::Style;
use super::output::write_diagnostic;
use super::plan::{OutputMode, WatchPlan};
use super::sanitize::for_display;
use super::session::Session;
use super::target::Target;
use crate::VkError;
use crate::cli_args::watch::ColorPolicy;
use crate::cli_args::{TransportPolicy, WatchArgs};
use crate::cli_common::{cancellation, early_mode::EarlyMode};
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

/// The process streams a watch invocation writes to.
pub(crate) struct Streams<'a> {
    /// Standard output: the result document or the human transcript.
    pub(crate) stdout: &'a mut dyn Write,
    /// Standard error: diagnostics.
    pub(crate) stderr: &'a mut dyn Write,
    /// Whether standard output is a terminal, for automatic colour.
    pub(crate) is_stdout_terminal: bool,
}

/// Run `watch` and return the process exit code.
pub(crate) async fn run(
    invocation: &Invocation<'_>,
    env: &dyn EnvSource,
    streams: &mut Streams<'_>,
) -> u8 {
    let mode = OutputMode::from_json_flag(invocation.cli.json);
    match observe_target(invocation, env, mode, streams).await {
        Ok(exit_code) => exit_code,
        Err(diagnostic) => report(mode, &diagnostic, streams.stderr),
    }
}

/// Validate the invocation, compose the production adapters, and observe.
async fn observe_target(
    invocation: &Invocation<'_>,
    env: &dyn EnvSource,
    mode: OutputMode,
    streams: &mut Streams<'_>,
) -> Result<u8, Diagnostic> {
    // The clock starts first so that the deadline covers configuration,
    // authentication, and every later pause.
    let clock = SystemClock::new();
    let plan = prepare(invocation)?;
    refuse_unavailable_capabilities(&plan)?;
    let host = host_config::locate(env).and_then(|path| host_config::load(&path))?;
    let key = load_signing_key(&host.private_key_path)?;
    let http = HyperHttp::new();
    let counts = RequestCounts::default();
    let budget = FileBudget::new(
        LedgerStore::locate(env),
        &clock,
        (host.api_origin.authority(), &host.app_id),
        host.reserves,
    );
    let provider = LocalKeyProvider::new(
        &host.app_id,
        key,
        ApiClient::new(&http, &host.api_origin, &counts, &budget),
        &clock,
    );
    let session = Session {
        plan: &plan,
        host: &host,
        http: &http,
        clock: &clock,
        provider: &provider,
        counts: &counts,
        budget: &budget,
        capability: &budget,
        mode,
        style: style_of(&plan, env, streams.is_stdout_terminal),
    };
    session.run(pin!(cancellation()), streams.stdout).await
}

/// Refuse options whose capability a later milestone delivers.
///
/// Refusing is the safe answer: polling when the caller required a stream
/// would report a verdict for a question they did not ask.
fn refuse_unavailable_capabilities(plan: &WatchPlan) -> Result<(), Diagnostic> {
    if plan.transport == TransportPolicy::Sse && matches!(plan.target, Target::Run(_)) {
        return Err(Diagnostic::new(
            DiagnosticClass::ObservationUnavailable,
            "transport_unavailable",
            "event streams cover pull requests only; a workflow run is polled",
        )
        .with_accepted(vec!["auto".to_owned(), "poll".to_owned()]));
    }
    Ok(())
}

/// Decide how the human transcript is decorated.
///
/// `--plain` wins over `--color always`: it promises no decoration at all.
fn style_of(plan: &WatchPlan, env: &dyn EnvSource, is_stdout_terminal: bool) -> Style {
    if plan.is_plain {
        return Style::PLAIN;
    }
    let is_colour_disabled = env.get("NO_COLOR").is_some_and(|value| !value.is_empty());
    Style::decorated(match plan.color {
        ColorPolicy::Always => true,
        ColorPolicy::Never => false,
        ColorPolicy::Auto => is_stdout_terminal && !is_colour_disabled,
    })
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
/// The target, the framing flags, and the revision policy describe this
/// invocation; a configuration file or environment variable must not change
/// them, least of all the framing that was already decided from `argv`.
fn with_command_line_only_fields(merged: WatchArgs, cli: &WatchArgs) -> WatchArgs {
    WatchArgs {
        target: cli.target.clone(),
        expect_head: cli.expect_head.clone(),
        follow_head: cli.follow_head,
        json: cli.json,
        stream: cli.stream,
        no_input: cli.no_input,
        required: cli.required,
        transport: merged.transport,
        timeout: merged.timeout,
        limit: merged.limit,
        plain: merged.plain,
        color: merged.color,
    }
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

/// Name the arguments the rejected one conflicts with, when `clap` says.
/// These are usage forms such as `--expect-head <SHA>`, never values.
fn conflicting_with(error: &clap::Error) -> String {
    let others = match error.get(ContextKind::PriorArg) {
        Some(ContextValue::String(argument)) => argument.clone(),
        Some(ContextValue::Strings(arguments)) => arguments.join(", "),
        _ => return String::new(),
    };
    format!(" cannot be used with {}", for_display(&others))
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
    // An unknown argument is whatever the caller typed, which may be a
    // misplaced secret; only arguments this program defines are named.
    let named = match error.kind() {
        ErrorKind::UnknownArgument => None,
        _ => error.get(ContextKind::InvalidArg),
    };
    let message = match named {
        Some(ContextValue::String(argument)) => {
            format!(
                "{summary}: {}{}",
                for_display(argument),
                conflicting_with(error)
            )
        }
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

#[cfg(test)]
#[path = "entry/config_tests.rs"]
mod config_tests;

#[cfg(test)]
mod tests {
    //! Tests for how the transcript's decoration is chosen.

    use clap::Parser as _;
    use ortho_config::MapEnv;
    use rstest::rstest;

    use super::{Style, WatchArgs, WatchPlan, style_of, with_command_line_only_fields};

    #[rstest]
    #[case::unset(false)]
    #[case::set(true)]
    fn invocation_fields_come_only_from_the_cli(#[case] enabled: bool) {
        let cli = WatchArgs {
            target: "https://github.com/o/r/pull/1".into(),
            required: enabled,
            expect_head: enabled.then(|| "a".repeat(40)),
            follow_head: !enabled,
            json: enabled,
            stream: enabled,
            no_input: enabled,
            ..WatchArgs::default()
        };
        let merged = WatchArgs {
            target: "invalid".into(),
            required: !enabled,
            expect_head: (!enabled).then(|| "b".repeat(40)),
            follow_head: enabled,
            json: !enabled,
            stream: !enabled,
            no_input: !enabled,
            timeout: Some("2m".into()),
            ..WatchArgs::default()
        };
        let actual = with_command_line_only_fields(merged, &cli);
        assert_eq!(actual.target, cli.target, "retain the requested target");
        assert_eq!(actual.required, cli.required, "retain the verdict policy");
        assert_eq!(
            actual.expect_head, cli.expect_head,
            "retain the pinned revision"
        );
        assert_eq!(
            actual.follow_head, cli.follow_head,
            "retain the follow policy"
        );
        assert_eq!(actual.json, cli.json, "retain output framing");
        assert_eq!(actual.stream, cli.stream, "retain streaming policy");
        assert_eq!(actual.no_input, cli.no_input, "retain input policy");
        assert_eq!(
            actual.timeout.as_deref(),
            Some("2m"),
            "preserve preferences"
        );
    }
    use crate::{Cli, Commands};

    #[rstest]
    #[case::plain_beats_forced_colour(&["--plain", "--color", "always"], Style::PLAIN)]
    #[case::plain_alone(&["--plain"], Style::PLAIN)]
    #[case::forced_colour(&["--color", "always"], Style::decorated(true))]
    #[case::terminal_by_default(&[], Style::decorated(true))]
    #[case::never(&["--color", "never"], Style::decorated(false))]
    fn decoration_follows_the_options(#[case] options: &[&str], #[case] expected: Style) {
        let arguments = ["vk", "watch", "https://github.com/o/r/pull/1"]
            .iter()
            .chain(options);
        let cli = Cli::try_parse_from(arguments).expect("the arguments parse");
        let Commands::Watch(watch) = cli.command else {
            panic!("the arguments name the watch command");
        };
        let plan = WatchPlan::from_args(&watch, false).expect("the arguments are valid");
        assert_eq!(
            style_of(&plan, &MapEnv::new(), true),
            expected,
            "unexpected decoration for {options:?} on a terminal"
        );
    }
}
