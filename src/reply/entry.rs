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

use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use ortho_config::ProcessEnv;
use tokio::time::Instant;
use tracing::Instrument;
use uuid::Uuid;

use super::{CommentKind, Failure, ReplyHttpApi, ReplyResult, RunInput, host_config};
use crate::cli_args::{GlobalArgs, ReplyArgs};
use crate::{fs_access, watch};

/// Report a grammar error without echoing arguments (including message text).
pub(crate) fn usage(json: bool) -> u8 {
    report(json, &Failure::usage("invalid_arguments"))
}

/// Run one reply. For example, a successful preview writes the message and exits zero.
pub(crate) async fn run_reply(
    cli: ReplyArgs,
    global: GlobalArgs,
    config_path: Option<&Path>,
    env: &ProcessEnv,
) -> u8 {
    let effects = Effects {
        read: fs_access::read_private_file,
        discover: || Box::pin(discovery::repository()),
        clock: Clock {
            now: Instant::now,
            wall: std::time::SystemTime::now,
        },
        cancel: runtime::cancellation(watch::cancellation()),
        generate: Uuid::new_v4,
        trace: telemetry::start,
        env,
    };
    execute(cli, global, config_path, effects).await
}

/// Git is needed only for a valid short reference without an explicit repository.
type Discover = fn() -> futures::future::BoxFuture<'static, Result<Option<String>, Failure>>;

/// Runtime adapters and sources selected by the binary entry point.
struct Effects<'a> {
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
    /// The binary chooses whether to install a recorder and subscriber.
    trace: fn(bool, &ProcessEnv) -> Option<telemetry::Trace>,
    /// Environment supplied by the binary.
    env: &'a ProcessEnv,
}

/// Use injected effects through validation, dispatch and delivery.
async fn execute(
    cli: ReplyArgs,
    global: GlobalArgs,
    config_path: Option<&Path>,
    effects: Effects<'_>,
) -> u8 {
    let start = (effects.clock.now)();
    let cancel = &effects.cancel;
    let generate = effects.generate;
    let early_json = cli.json;
    let selected = config_path.map(Path::to_path_buf);
    let load = move |args: &ReplyArgs| preferences(args, selected.as_deref());
    let (cli, prefs) = match load_preferences(cli, start, cancel, load).await {
        Ok(loaded) => loaded,
        Err(error) => return report(early_json, &error),
    };
    let json = prefs.json;
    let trace = (effects.trace)(json, effects.env);
    let limit = match deadline(start, &prefs) {
        Ok(limit) => limit,
        Err(error) => return report(json, &error),
    };
    let run_id = generate()
        .simple()
        .to_string()
        .chars()
        .take(16)
        .collect::<String>();
    let span = tracing::info_span!("reply", operation = "reply", run_id = %run_id);
    let result = invoke(
        Invocation {
            cli,
            prefs,
            global,
            generate,
        },
        limit,
        &effects,
    )
    .instrument(span)
    .await;
    Delivery {
        json,
        limit,
        cancel,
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

/// Validate every caller input before opening the dedicated token file.
async fn invoke(
    invocation: Invocation,
    deadline: Instant,
    effects: &Effects<'_>,
) -> Result<ReplyResult, CommandFailure> {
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
    let stages = runtime::Stages::new(deadline, cancel);
    let surface = input.reference.kind;
    let result = super::run(&api, input, &lifecycle, &stages).await;
    telemetry::record_attempt(surface, &result);
    Ok(ReplyResult::from_completion(result?, api.requests()))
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
    effects: &Effects<'_>,
) -> Result<(RunInput, ReplyHttpApi, String), CommandFailure> {
    let timeout = Duration::from_secs(command.global.http_timeout.unwrap_or(10));
    let connect_timeout = Duration::from_secs(command.global.connect_timeout.unwrap_or(5));
    let reference = resolve_reference(&command, effects.discover).await?;
    let input = tokio::task::spawn_blocking(move || inputs(command, reference))
        .await
        .map_err(|_| Failure::new("failed", "input_unavailable"))??;
    let pending = host_config::load(effects.env, deadline, effects.read)
        .await
        .map_err(|error| host_failure(&error))?;
    let credentials = pending
        .resolve(async || host_config::lookup(effects.env, deadline, effects.clock.now).await)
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
        "invalid_configuration" | "config_too_permissive" => Failure::usage(error.code),
        "timeout" => Failure::new("timeout", "timeout"),
        code => Failure::authentication(code),
    };
    CommandFailure {
        failure,
        mode: error.mode,
    }
}

/// Extract caller-supplied values independently of file and environment preferences.
fn inputs(command: Invocation, reference: super::Reference) -> Result<RunInput, Failure> {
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
        (None, Some(path)) => read_body(&path)?,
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
fn read_body(path: &Path) -> Result<String, Failure> {
    let reader: Box<dyn Read> = if path == Path::new("-") {
        Box::new(io::stdin().lock())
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
