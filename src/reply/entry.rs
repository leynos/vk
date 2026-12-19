//! Join CLI-only write inputs, layered preferences and trusted host settings.

pub(crate) mod diagnostic;
pub(crate) mod output;
mod preferences;
mod presentation;
mod telemetry;
use super::runtime::{self, Cancel};
use preferences::{deadline, load_preferences, preferences};
use presentation::{deliver, report};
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
use crate::{fs_access, ref_parser, watch};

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
        cancel: runtime::cancellation(watch::cancellation()),
        generate: Uuid::new_v4,
        trace: telemetry::start,
        env,
    };
    execute(cli, global, config_path, effects).await
}

/// The binary entry point supplies the only process-wide effects.
struct Effects<'a> {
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
    let start = Instant::now();
    let Effects {
        cancel,
        generate,
        trace,
        env,
    } = effects;
    let early_json = cli.json;
    let selected = config_path.map(Path::to_path_buf);
    let load = move |args: &ReplyArgs| preferences(args, selected.as_deref());
    let (cli, prefs) = match load_preferences(cli, start, &cancel, load).await {
        Ok(loaded) => loaded,
        Err(error) => return report(early_json, &error),
    };
    let json = prefs.json;
    let trace = trace(json, env);
    let limit = match deadline(start, &prefs) {
        Ok(limit) => limit,
        Err(error) => return report(json, &error),
    };
    let run_id = generate().simple().to_string();
    let span = tracing::info_span!("reply", operation = "reply", run_id = %run_id.chars().take(16).collect::<String>());
    let result = invoke(
        Invocation {
            cli,
            prefs,
            global,
            generate,
        },
        limit,
        env,
        &cancel,
    )
    .instrument(span)
    .await;
    let status = match result {
        Ok(result) => deliver(json, result, limit, &cancel).await,
        Err(error) => report(json, &error),
    };
    if let Some(trace) = trace {
        trace.finish(limit);
    }
    status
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
    env: &ProcessEnv,
    cancel: &Cancel,
) -> Result<ReplyResult, Failure> {
    let global = &invocation.global;
    if global.github_token.is_some() || global.transcript.is_some() {
        return Err(Failure::usage("incompatible_option"));
    }

    let (input, api, lifecycle) = tokio::select! {
        biased;
        () = cancel.clone() => return Err(Failure::new("interrupted", "interrupted")),
        () = tokio::time::sleep_until(deadline) => return Err(Failure::new("timeout", "timeout")),
        result = prepare(invocation, deadline, env) => result?,
    };
    let result = super::run(&api, input, &lifecycle, cancel).await?;
    Ok(ReplyResult::from_completion(result, api.requests()))
}

/// Resolve short references without looking up the current branch.
fn repository() -> Option<String> {
    ref_parser::repo_from_fetch_head_impl(None)
        .or_else(|| ref_parser::repo_from_origin_impl(None))
        .map(|repo| format!("{}/{}", repo.owner, repo.name))
}

/// Read the body and Git metadata outside the asynchronous executor.
async fn prepare(
    command: Invocation,
    deadline: Instant,
    env: &ProcessEnv,
) -> Result<(RunInput, ReplyHttpApi, String), Failure> {
    let timeout = Duration::from_secs(command.global.http_timeout.unwrap_or(10));
    let connect_timeout = Duration::from_secs(command.global.connect_timeout.unwrap_or(5));
    let input = tokio::task::spawn_blocking(move || inputs(command, deadline))
        .await
        .map_err(|_| Failure::new("failed", "input_unavailable"))??;
    let credentials = host_config::load(env, deadline)
        .await
        .map_err(|error| host_failure(&error))?;
    let api = ReplyHttpApi::new(
        &credentials.token,
        &credentials.origin,
        timeout,
        connect_timeout,
    )?;
    Ok((input, api, credentials.lifecycle))
}

/// Translate the checked host reader's failure without printing sensitive paths.
fn host_failure(error: &host_config::HostError) -> Failure {
    let mut failure = match error.code {
        "invalid_configuration" | "config_too_permissive" => Failure::usage(error.code),
        "timeout" => Failure::new("timeout", "timeout"),
        code => Failure::authentication(code),
    };
    failure.mode = error.mode;
    failure
}

/// Extract caller-supplied values independently of file and environment preferences.
fn inputs(command: Invocation, deadline: Instant) -> Result<RunInput, Failure> {
    let Invocation {
        cli,
        prefs,
        global,
        generate,
    } = command;
    let repo = global.repo;
    let default_repo = cli.repo.or(repo).or_else(|| {
        (!cli.reference.starts_with("https://"))
            .then(repository)
            .flatten()
    });
    let reference = super::parse_reference(&cli.reference, default_repo.as_deref().into())?;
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
        deadline,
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
