//! Join CLI-only write inputs, layered preferences and trusted host settings.

#[cfg(test)]
mod tests;

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use ortho_config::{EnvSource, ProcessEnv};
use tokio::time::Instant;
use tracing::Instrument;
use uuid::Uuid;

use super::{CommentKind, Failure, ReplyHttpApi, ReplyResult, RunInput, host_config};
use crate::cli_args::{GlobalArgs, ReplyArgs};
use crate::{config_loader, fs_access, ref_parser, watch};

/// Report a grammar error without echoing arguments (including message text).
pub(crate) fn usage(json: bool) -> u8 {
    let mut failure = Failure::usage("invalid_arguments");
    failure.message = concat!(
        "Expected a comment URL or [N]#discussion_rID or [N]#issuecomment-ID ",
        "and exactly one of --message or --body-file. See vk reply --help."
    )
    .into();
    report(json, &failure)
}

/// Run one reply. For example, a successful preview writes the message and exits zero.
pub(crate) async fn run_reply(
    cli: ReplyArgs,
    global: GlobalArgs,
    config_path: Option<&Path>,
    env: &ProcessEnv,
) -> u8 {
    let start = Instant::now();
    let early_json = cli.json;
    let (cli, prefs) = match load_preferences(cli, config_path, start, preferences).await {
        Ok(loaded) => loaded,
        Err(error) => return report(early_json, &error),
    };
    let json = prefs.json;
    if !json {
        init_tracing(env);
    }
    let limit = match deadline(start, &prefs) {
        Ok(limit) => limit,
        Err(error) => return report(json, &error),
    };
    let run_id = Uuid::new_v4().simple().to_string();
    let span = tracing::info_span!("reply", operation = "reply", run_id = %run_id.chars().take(16).collect::<String>());
    let result = invoke(Invocation { cli, prefs, global }, limit, env)
        .instrument(span)
        .await;
    match result {
        Ok(result) => deliver(json, result, limit).await,
        Err(error) => report(json, &error),
    }
}

/// Keep the recovery fields outside the blocking writer. On failure the
/// command exits immediately, releasing a stalled descriptor with the process.
async fn deliver(json: bool, result: ReplyResult, limit: Instant) -> u8 {
    let mut bytes = Vec::new();
    if render(&mut bytes, json, &result).is_err() || Instant::now() >= limit {
        return report(json, &output_failure(result));
    }
    let writer = tokio::task::spawn_blocking(move || {
        let mut out = io::stdout().lock();
        out.write_all(&bytes)?;
        out.flush()
    });
    tokio::select! {
        biased;
        () = watch::cancellation() => {}
        () = tokio::time::sleep_until(limit) => {}
        written = writer => if matches!(written, Ok(Ok(()))) { return 0; },
    }
    report(json, &output_failure(result))
}

/// A broken output stream cannot undo a verified remote write. Keep its
/// recovery information separate from potentially sensitive I/O error text.
fn output_failure(result: ReplyResult) -> Failure {
    let mut failure = Failure::new("failed", "output_failed", 1);
    failure.message = "Could not write the reply result to stdout.".into();
    failure.tracking_id = Some(result.tracking.id);
    if let Some(reply) = result.reply {
        failure.write_state = "posted";
        failure.reply_url = Some(reply.url);
    }
    failure
}

/// Only reply-owned spans may reach stderr, even with a broad `RUST_LOG`.
fn init_tracing(env: &impl EnvSource) {
    use tracing_subscriber::fmt::format::FmtSpan;
    let enabled = env.get("VK_REPLY_TRACE").is_some_and(|value| value == "1");
    let (filter, events) = if enabled {
        ("vk::reply=info", FmtSpan::CLOSE)
    } else {
        ("vk::reply=warn", FmtSpan::NONE)
    };
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_span_events(events)
        .with_ansi(false)
        .with_writer(io::stderr)
        .init();
}

/// Both the provisional startup budget and the merged deadline use the same
/// start time, so preference loading never resets the invocation clock.
fn deadline(start: Instant, options: &ReplyArgs) -> Result<Instant, Failure> {
    let duration = watch::duration::parse_timeout(options.timeout.as_deref().unwrap_or("60s"))
        .ok()
        .filter(|duration| *duration <= Duration::from_mins(10))
        .ok_or_else(|| Failure::usage("invalid_timeout"))?;
    Ok(start + duration)
}

/// Only the CLI or the default can bound the initial read. The worker owns
/// its inputs and performs no writes if the caller exits during a stalled read.
async fn load_preferences(
    cli: ReplyArgs,
    path: Option<&Path>,
    start: Instant,
    load: impl FnOnce(&ReplyArgs, Option<&Path>) -> Result<ReplyArgs, Failure> + Send + 'static,
) -> Result<(ReplyArgs, ReplyArgs), Failure> {
    let limit = deadline(start, &cli)?;
    let selected = path.map(Path::to_path_buf);
    let task = tokio::task::spawn_blocking(move || {
        let prefs = load(&cli, selected.as_deref())?;
        Ok((cli, prefs))
    });
    tokio::select! {
        biased;
        () = watch::cancellation() => Err(Failure::new("interrupted", "interrupted", 130)),
        () = tokio::time::sleep_until(limit) => Err(Failure::new("timeout", "timeout", 8)),
        result = task => result.map_err(|_| Failure::new("failed", "input_unavailable", 1))?,
    }
}

/// Merge only ordinary preferences. The validated source and target always come from argv.
fn preferences(cli: &ReplyArgs, path: Option<&Path>) -> Result<ReplyArgs, Failure> {
    let selected = config_loader::selected_config_path(path)
        .map_err(|_| Failure::usage("invalid_configuration"))?;
    config_loader::load_subcommand_args(cli, selected.as_deref())
        .map_err(|_| Failure::usage("invalid_configuration"))
}

/// Inputs to validate together before trusted credential access.
struct Invocation {
    /// CLI-only operands and switches.
    cli: ReplyArgs,
    /// Layered ordinary preferences.
    prefs: ReplyArgs,
    /// Global command-line options without ambient credentials.
    global: GlobalArgs,
}

/// Validate every caller input before opening the dedicated token file.
async fn invoke(
    invocation: Invocation,
    deadline: Instant,
    env: &ProcessEnv,
) -> Result<ReplyResult, Failure> {
    let global = &invocation.global;
    if global.github_token.is_some() || global.transcript.is_some() {
        return Err(Failure::usage("incompatible_option"));
    }

    let (input, api, lifecycle) = tokio::select! {
        biased;
        () = watch::cancellation() => return Err(Failure::new("interrupted", "interrupted", 130)),
        () = tokio::time::sleep_until(deadline) => return Err(Failure::new("timeout", "timeout", 8)),
        result = prepare(invocation, deadline, env) => result?,
    };
    super::run(&api, input, &lifecycle).await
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
    let Invocation { cli, prefs, global } = command;
    let repo = global.repo;
    let input = tokio::task::spawn_blocking(move || inputs(cli, &prefs, repo, deadline))
        .await
        .map_err(|_| Failure::new("failed", "input_unavailable", 1))??;
    let credentials = host_config::load(env, deadline)
        .await
        .map_err(|error| host_failure(&error))?;
    let api = ReplyHttpApi::new(
        &credentials.token,
        &credentials.origin,
        Duration::from_secs(global.http_timeout.unwrap_or(10)),
        Duration::from_secs(global.connect_timeout.unwrap_or(5)),
    )?;
    Ok((input, api, credentials.lifecycle))
}

/// Translate the checked host reader's failure without printing sensitive paths.
fn host_failure(error: &host_config::HostError) -> Failure {
    let mut failure = match error.code {
        "invalid_configuration" | "config_too_permissive" => Failure::usage(error.code),
        "timeout" => Failure::new("timeout", "timeout", 8),
        code => Failure::authentication(code),
    };
    if let Some(mode) = error.mode {
        failure.message = format!("{} (mode {mode:o}). Use chmod 600.", error.code);
    }
    failure
}

/// Extract caller-supplied values independently of file and environment preferences.
fn inputs(
    cli: ReplyArgs,
    prefs: &ReplyArgs,
    repo: Option<String>,
    deadline: Instant,
) -> Result<RunInput, Failure> {
    let default_repo = cli.repo.or(repo).or_else(|| {
        (!cli.reference.starts_with("https://"))
            .then(repository)
            .flatten()
    });
    let reference = super::parse_reference(&cli.reference, default_repo.as_deref().into())
        .map_err(|mut error| {
            error.message = concat!(
                "Use a GitHub comment URL, [N]#discussion_rID or [N]#issuecomment-ID. ",
                "For short references supply --repo OWNER/REPO or a Git checkout."
            )
            .into();
            error
        })?;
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
        tracking_id: supplied.unwrap_or_else(Uuid::new_v4).to_string(),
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

/// Render the only stdout record. A hidden marker still needs a recovery ID.
fn render(out: &mut impl Write, json: bool, result: &ReplyResult) -> io::Result<()> {
    if json {
        serde_json::to_writer(&mut *out, result)?;
        return writeln!(out);
    }
    if let Some(message) = &result.message {
        writeln!(
            out,
            "{} {}\n---\n{message}\n---",
            result.target.kind, result.target.url
        )?;
    } else if let Some(reply) = &result.reply {
        writeln!(out, "{}", reply.url)?;
    }
    writeln!(out, "Tracking-ID: {}", result.tracking.id)
}

/// An unavailable stderr must never change the write classification.
fn report(json: bool, error: &Failure) -> u8 {
    let mut out = io::stderr().lock();
    if json {
        let _ = serde_json::to_writer(&mut out, error);
        let _ = writeln!(out);
    } else {
        let _ = writeln!(out, "Error: {} ({})", error.message, error.write_state);
        if let Some(delay) = error.retry_after_seconds {
            let _ = writeln!(out, "Retry after {delay} seconds.");
        }
        if let Some(id) = &error.tracking_id {
            let _ = writeln!(out, "Tracking-ID: {id}");
        }
        if let Some(url) = &error.reply_url {
            let _ = writeln!(out, "{url}");
        }
    }
    error.exit_code
}
