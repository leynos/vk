//! Join CLI-only write inputs, layered preferences and trusted host settings.

pub(crate) mod diagnostic;
mod discovery;
pub(crate) mod output;
mod preferences;
mod presentation;
mod telemetry;
use super::api::Clock;
use super::runtime::{self, Cancel};
use diagnostic::CommandFailure;
use preferences::{deadline, load_preferences, preferences};
use presentation::{Delivery, report};
#[cfg(test)]
mod tests;

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ortho_config::{EnvSource, ScanEnvSource};
use tokio::time::Instant;
use tracing::Instrument;
use uuid::Uuid;

use super::{CommentKind, Failure, ReplyHttpApi, ReplyResult, RunInput, host_config};
use crate::cli_args::{GlobalArgs, ReplyArgs};
use crate::{cli_common, fs_access};

/// Report a grammar error without echoing arguments (including message text).
pub(crate) fn usage(json: bool) -> u8 {
    report(
        json,
        &Failure::usage("invalid_arguments"),
        &Streams::terminal().error,
    )
}

/// Run one reply. For example, a successful preview writes the message and exits zero.
pub(crate) async fn run_reply<E: EnvSource + ScanEnvSource + 'static>(
    cli: ReplyArgs,
    global: GlobalArgs,
    config_path: Option<&Path>,
    env: std::sync::Arc<E>,
) -> u8 {
    let effects = Effects {
        read: fs_access::read_private_file,
        discover: || Box::pin(discovery::repository()),
        clock: Clock {
            now: Instant::now,
            wall: std::time::SystemTime::now,
        },
        cancel: runtime::cancellation(cli_common::cancellation()),
        generate: Uuid::new_v4,
        streams: Streams::terminal(),
        lookup: |env, deadline, now| Box::pin(host_config::lookup(env, deadline, now)),
        env: env.as_ref(),
    };
    let start = (effects.clock.now)();
    let selected = config_path.map(Path::to_path_buf);
    let prefs_env = std::sync::Arc::clone(&env);
    let load = move |args: &ReplyArgs| {
        let merged =
            preferences::request_timeouts(global, selected.as_deref(), Arc::clone(&prefs_env))?;
        let prefs = preferences(args, selected.as_deref(), prefs_env)?;
        Ok((prefs, merged))
    };
    let early_json = cli.json;
    let (cli, prefs, global) = match load_preferences(cli, start, &effects.cancel, load).await {
        Ok(loaded) => loaded,
        Err(error) => return report(early_json, &error, &effects.streams.error),
    };
    let limit = match deadline(start, &prefs) {
        Ok(limit) => limit,
        Err(error) => return report(prefs.json, &error, &effects.streams.error),
    };
    let trace = telemetry::start(prefs.json, env.as_ref(), telemetry::install);
    execute(
        Invocation {
            cli,
            prefs,
            global,
            generate: effects.generate,
        },
        effects,
        limit,
        trace,
    )
    .await
}

/// A complete record is written under one stream lock on a blocking worker.
type Sink = Arc<dyn Fn(&[u8]) -> io::Result<()> + Send + Sync>;

/// Process streams bound only by command entry points.
struct Streams {
    /// Open stdin only for an explicit dash.
    input: fn() -> Box<dyn Read>,
    /// Result records.
    output: Sink,
    /// Diagnostics and optional trace records.
    error: Sink,
}

impl Streams {
    /// For example, JSON diagnostics always go to the error stream.
    fn terminal() -> Self {
        Self {
            input: || Box::new(io::stdin().lock()),
            output: Arc::new(|bytes| {
                let mut output = io::stdout().lock();
                output.write_all(bytes)?;
                output.flush()
            }),
            error: Arc::new(|bytes| io::stderr().lock().write_all(bytes)),
        }
    }
}

/// Resolve the account only when the policy permits running gh.
type Lookup<E> = fn(
    &E,
    Instant,
    fn() -> Instant,
) -> futures::future::BoxFuture<'_, Result<String, &'static str>>;

/// Git is needed only for a valid short reference without an explicit repository.
type Discover = fn() -> futures::future::BoxFuture<'static, Result<Option<String>, Failure>>;

/// Runtime adapters and sources selected by the binary entry point.
struct Effects<'a, E> {
    /// Permission-checked host files only.
    read: host_config::Reader,
    /// Fallible, bounded checkout discovery.
    discover: Discover,
    /// Request deadline and rate-limit observation sources.
    clock: Clock,
    /// Shared listener retained until final delivery.
    cancel: Cancel,
    /// Source for independent run and correlation IDs.
    generate: fn() -> Uuid,
    /// Explicitly trusted lifecycle identity source.
    lookup: Lookup<E>,
    /// Input and record sinks.
    streams: Streams,
    /// Environment supplied by the binary.
    env: &'a E,
}

/// Use injected effects through validation, dispatch and delivery.
async fn execute(
    invocation: Invocation,
    effects: Effects<'_, impl EnvSource>,
    limit: Instant,
    trace: Option<telemetry::Trace>,
) -> u8 {
    let json = invocation.prefs.json;
    let generate = effects.generate;
    let run_id = generate()
        .simple()
        .to_string()
        .chars()
        .take(16)
        .collect::<String>();
    let span = tracing::info_span!("reply", operation = "reply", run_id = %run_id);
    let result = invoke(invocation, limit, &effects)
        .instrument(span.clone())
        .await
        .and_then(|attempt| {
            span.in_scope(|| {
                telemetry::record_attempt(attempt.surface, &attempt.outcome);
                Ok(ReplyResult::from_completion(
                    attempt.outcome?,
                    attempt.requests,
                ))
            })
        });
    Delivery {
        json,
        limit,
        cancel: &effects.cancel,
        streams: &effects.streams,
        now: effects.clock.now,
    }
    .complete(result, &run_id, trace)
    .await
}

/// Inputs to validate together before trusted credential access.
struct Invocation {
    /// CLI-only operands and switches.
    cli: ReplyArgs,
    /// Layered ordinary preferences.
    prefs: ReplyArgs,
    /// Global command-line options without ambient credentials.
    global: GlobalArgs,
    /// Generate the tracking ID only if the caller omitted it.
    generate: fn() -> Uuid,
}

/// Completed domain invocation plus the transport facts needed at the edge.
struct Attempt {
    /// Surface selected during reference validation.
    surface: CommentKind,
    /// Preserve failed attempts for the same telemetry as successful ones.
    outcome: Result<super::service::Completion, Failure>,
    /// Count includes all read-back and reconciliation requests.
    requests: u32,
}

/// Validate every caller input before opening the dedicated token file.
async fn invoke(
    invocation: Invocation,
    deadline: Instant,
    effects: &Effects<'_, impl EnvSource>,
) -> Result<Attempt, CommandFailure> {
    let cancel = &effects.cancel;
    let global = &invocation.global;
    if global.github_token.is_some() || global.transcript.is_some() {
        return Err(Failure::usage("incompatible_option").into());
    }

    let (input, api, lifecycle) = tokio::select! {
        biased;
        () = cancel.clone() => return Err(Failure::new("interrupted", "interrupted").into()),
        () = tokio::time::sleep_until(deadline) => return Err(Failure::new("timeout", "timeout").into()),
        result = prepare(invocation, deadline, effects) => result?,
    };
    let stages = runtime::Stages::new(deadline, cancel, effects.clock.now);
    let surface = input.reference.kind;
    let outcome = super::run(&api, input, &lifecycle, &stages).await;
    Ok(Attempt {
        surface,
        outcome,
        requests: api.requests(),
    })
}

/// Parse first so an invalid reference cannot launch Git or mask a grammar error.
async fn resolve_reference(
    command: &Invocation,
    discover: Discover,
) -> Result<super::Reference, Failure> {
    let default = command
        .cli
        .repo
        .as_deref()
        .or(command.global.repo.as_deref());
    let reference = &command.cli.reference;
    match super::parse_reference(reference, default.into()) {
        Err(error) if error.code == "repository_unavailable" => {
            let repo = discover().await?;
            super::parse_reference(reference, repo.as_deref().into())
        }
        result => result,
    }
}

/// Read the body and Git metadata outside the asynchronous executor.
async fn prepare(
    command: Invocation,
    deadline: Instant,
    effects: &Effects<'_, impl EnvSource>,
) -> Result<(RunInput, ReplyHttpApi, String), CommandFailure> {
    let timeout = Duration::from_secs(
        command
            .global
            .http_timeout
            .unwrap_or(crate::github_request::DEFAULT_HTTP_TIMEOUT_SECS),
    );
    let connect_timeout = Duration::from_secs(
        command
            .global
            .connect_timeout
            .unwrap_or(crate::github_request::DEFAULT_CONNECT_TIMEOUT_SECS),
    );
    let selector = command.cli.posting_credential.clone();
    let reference = resolve_reference(&command, effects.discover).await?;
    let stdin = effects.streams.input;
    let input = tokio::task::spawn_blocking(move || inputs(command, reference, stdin))
        .await
        .map_err(|_| Failure::new("failed", "input_unavailable"))??;
    let pending = host_config::load(effects.env, deadline, selector.as_deref(), effects.read)
        .await
        .map_err(|error| host_failure(&error))?;
    let credentials = pending
        .resolve(async || (effects.lookup)(effects.env, deadline, effects.clock.now).await)
        .await
        .map_err(|error| host_failure(&error))?;
    let api = ReplyHttpApi::new(
        &credentials.token,
        &credentials.origin,
        (timeout, connect_timeout),
        effects.clock,
    )?;
    Ok((input, api, credentials.lifecycle))
}

/// Translate the checked host reader's failure without printing sensitive paths.
fn host_failure(error: &host_config::HostError) -> CommandFailure {
    let failure = match error.code {
        "invalid_configuration"
        | "config_too_permissive"
        | "conflicting_token_sources"
        | "empty_token_pool"
        | "duplicate_token_name"
        | "credential_selection_required"
        | "unknown_reply_credential" => Failure::usage(error.code),
        "timeout" => Failure::new("timeout", "timeout"),
        code => Failure::authentication(code),
    };
    CommandFailure {
        failure,
        mode: error.mode,
    }
}

/// Extract caller-supplied values independently of file and environment preferences.
fn inputs(
    command: Invocation,
    reference: super::Reference,
    stdin: fn() -> Box<dyn Read>,
) -> Result<RunInput, Failure> {
    let Invocation {
        cli,
        prefs,
        generate,
        ..
    } = command;
    if prefs.mention && reference.kind == CommentKind::Issue {
        return Err(Failure::usage("invalid_mention"));
    }
    let supplied = cli
        .tracking_id
        .as_deref()
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|_| Failure::usage("invalid_tracking_id"))?;
    let body = match (cli.message, cli.body_file) {
        (Some(text), None) => super::validate_body(&text)?,
        (None, Some(path)) => read_body(&path, stdin)?,
        _ => return Err(Failure::usage("invalid_body_source")),
    };
    let options = super::ComposeOptions {
        mention: prefs.mention,
        track: prefs.track,
    };
    Ok(RunInput {
        reference,
        body,
        tracking_id: supplied.unwrap_or_else(generate).to_string(),
        explicit_tracking_id: supplied.is_some(),
        options,
        dry_run: cli.dry_run,
    })
}

/// Stop at the first excess byte even if the source never reaches EOF.
fn read_body(path: &Path, stdin: fn() -> Box<dyn Read>) -> Result<String, Failure> {
    let reader: Box<dyn Read> = if path == Path::new("-") {
        stdin()
    } else {
        Box::new(fs_access::open_file(path).map_err(|_| Failure::usage("body_unreadable"))?)
    };
    let mut body = String::new();
    reader
        .take(60_001)
        .read_to_string(&mut body)
        .map_err(|_| Failure::usage("invalid_body"))?;
    super::validate_body(&body)
}
