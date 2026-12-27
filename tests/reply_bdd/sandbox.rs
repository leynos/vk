//! Run the executable with a private host file, simulated gh, and loopback HTTP.

use std::io;
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::process::Output;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use assert_cmd::Command;
use cap_std::fs::Dir;
use serde_json::Value;

use super::github::{self, Record};
use super::hostile::{selected_config, selected_lifecycle};

/// Observable process and HTTP outcomes.
#[derive(Default)]
pub(super) struct Outcome {
    /// Exit class.
    pub(super) code: i32,
    /// The only JSON document emitted by the invocation.
    pub(super) document: Value,
    /// Ordered HTTP calls.
    pub(super) record: Record,
    /// Whether another origin saw a connection.
    pub(super) redirected: bool,
}

/// Host credential layout used by a scenario.
#[derive(Clone, Copy, Default)]
pub(super) enum TokenPool {
    /// Existing singular `github_token_file` setting.
    #[default]
    Singular,
    /// One-entry `github_token_files` list using a tilde path.
    One,
    /// Two-entry `github_token_files` list using `CREDENTIALS_DIRECTORY`.
    Two,
}

/// Per-scenario overrides for host layout and CLI selection.
#[derive(Clone, Copy, Default)]
pub(super) struct Options<'a> {
    /// Optional credential selector passed on the command line.
    pub(super) selector: Option<&'a str>,
    /// Host token layout.
    pub(super) pool: TokenPool,
    /// Request a preview without posting.
    pub(super) dry_run: bool,
}

/// Shared filesystem and loopback context for one scenario invocation.
#[derive(Clone, Copy)]
pub(super) struct Sandbox<'a> {
    /// Private home directory capability.
    pub(super) dir: &'a Dir,
    /// Host path for `HOME` and credential expansion.
    pub(super) home: &'a Path,
    /// Independent trap listener address for redirects.
    pub(super) sink: SocketAddr,
}

/// Run a fresh singular-credential command against two loopback origins.
pub(super) fn run(case: &str, fragment: &str, repeat: bool) -> io::Result<Outcome> {
    run_with(case, fragment, repeat, Options::default())
}

/// Run a fresh command with overrides against two independent loopback origins.
pub(super) fn run_with(
    case: &str,
    fragment: &str,
    repeat: bool,
    options: Options<'_>,
) -> io::Result<Outcome> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let sink = TcpListener::bind("127.0.0.1:0")?;
    sink.set_nonblocking(true)?;
    let sink_address = sink.local_addr()?;
    let destination = format!("http://{sink_address}/user");
    let home = tempfile::tempdir()?;
    let dir = Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())?;
    let origin = format!("http://{}", listener.local_addr()?);
    let sandbox = Sandbox {
        dir: &dir,
        home: home.path(),
        sink: sink_address,
    };
    let scenario = Scenario {
        case,
        fragment,
        repeat,
        options,
    };
    let mut command = prepare(sandbox, scenario.case, &origin, scenario.options.pool)?;
    configure_command(sandbox, &mut command, scenario)?;
    let (output, record) = execute(listener, destination, scenario.case, command)?;
    decode(output, record, received_redirect(&sink)?)
}

/// One invocation's scenario inputs.
#[derive(Clone, Copy)]
struct Scenario<'a> {
    /// Precondition understood by the loopback server.
    case: &'a str,
    /// Comment fragment supplied as the reference.
    fragment: &'a str,
    /// Reuse the fixed tracking identifier.
    repeat: bool,
    /// Host-layout and CLI-selection overrides.
    options: Options<'a>,
}

/// Add invocation arguments and any hostile preference override.
fn configure_command(
    sandbox: Sandbox<'_>,
    command: &mut Command,
    scenario: Scenario<'_>,
) -> io::Result<()> {
    let timeout = timeouts(command, scenario.case);
    let number = if scenario.case == "the wrong reference number" {
        "124"
    } else {
        ""
    };
    command
        .env("HOME", sandbox.home)
        .env("XDG_CONFIG_HOME", sandbox.home)
        .env("PATH", sandbox.home)
        .args([
            "reply",
            &format!("{number}#{}", scenario.fragment),
            "--repo",
            "acme/widgets",
            "--message",
            "Applied.",
            "--timeout",
            timeout,
        ]);
    if matches!(scenario.options.pool, TokenPool::Two) {
        command.env("VK_CMDS_REPLY_POSTING_CREDENTIAL", github::NAME_B);
    }
    if let Some(selector) = scenario.options.selector {
        command.args(["--posting-credential", selector]);
    }
    apply_preferences(sandbox, command, scenario)?;
    if scenario.options.dry_run || scenario.case == "a preview" {
        command.arg("--dry-run");
    }
    if scenario.repeat {
        command.args(["--tracking-id", github::PREVIOUS]);
    }
    Ok(())
}

/// Select JSON preferences or a hostile selected configuration for the child.
fn apply_preferences(
    sandbox: Sandbox<'_>,
    command: &mut Command,
    scenario: Scenario<'_>,
) -> io::Result<()> {
    let hostile = match scenario.case {
        "a hostile selected configuration" => Some(false),
        "a hostile environment-selected configuration" => Some(true),
        _ => None,
    };
    if let Some(via_environment) = hostile {
        let lifecycle = selected_lifecycle(scenario.options.pool, scenario.options.selector);
        return selected_config(command, sandbox, via_environment, lifecycle);
    }
    if scenario.case != "default command preferences" {
        command.arg("--json");
    }
    Ok(())
}

/// A queued connection proves the redirect escaped the original origin.
fn received_redirect(sink: &TcpListener) -> io::Result<bool> {
    match sink.accept() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(error),
    }
}

/// Shut down the server and reclaim its log after the bounded child exits.
fn execute(
    listener: TcpListener,
    destination: String,
    case: &str,
    mut command: Command,
) -> io::Result<(Output, Record)> {
    let record = Arc::new(Mutex::new(Record::default()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let server = runtime.spawn(github::serve(
        listener,
        destination,
        case.to_owned(),
        Arc::clone(&record),
    ));
    let output = runtime.block_on(runtime.spawn_blocking(move || command.output()))??;
    server.abort();
    drop(runtime);
    let recorded = Arc::into_inner(record)
        .ok_or_else(|| io::Error::other("HTTP worker still active"))?
        .into_inner()
        .map_err(|_| io::Error::other("request log poisoned"))?;
    Ok((output, recorded))
}

/// Decode exactly one JSON document on the correct stream.
#[expect(
    clippy::panic_in_result_fn,
    reason = "Result propagates fixture errors while assertions identify contract failures"
)]
fn decode(output: Output, record: Record, redirected: bool) -> io::Result<Outcome> {
    let code = output
        .status
        .code()
        .ok_or_else(|| io::Error::other("signal or child timeout"))?;
    let (stream, silent) = if code == 0 {
        (output.stdout, output.stderr)
    } else {
        (output.stderr, output.stdout)
    };
    assert!(
        silent.is_empty(),
        "unexpected second output stream with exit {code}"
    );
    let document = serde_json::from_slice(&stream)?;
    Ok(Outcome {
        code,
        document,
        record,
        redirected,
    })
}

/// Never give the executable access to the real host's gh binary or config.
fn prepare(sandbox: Sandbox<'_>, case: &str, origin: &str, pool: TokenPool) -> io::Result<Command> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vk"));
    command.env_clear().timeout(Duration::from_secs(10));
    sandbox.dir.create_dir("vk")?;
    let lifecycle = if case.ends_with("gh lookup") {
        fake_gh(sandbox.dir, &mut command, case)?;
        "trust_gh_lifecycle_account = true"
    } else {
        "lifecycle_login = 'octocat'"
    };
    let credentials = match pool {
        TokenPool::Singular => {
            write(sandbox.dir, "token", github::CREDENTIAL, 0o600)?;
            "github_token_file = '~/token'\n".to_owned()
        }
        TokenPool::One => {
            write(sandbox.dir, github::NAME_A, github::CREDENTIAL_A, 0o600)?;
            format!("github_token_files = ['~/{}']\n", github::NAME_A)
        }
        TokenPool::Two => {
            write(sandbox.dir, github::NAME_A, github::CREDENTIAL_A, 0o600)?;
            write(sandbox.dir, github::NAME_B, github::CREDENTIAL_B, 0o600)?;
            command.env("CREDENTIALS_DIRECTORY", sandbox.home);
            format!(
                "github_token_files = ['${{CREDENTIALS_DIRECTORY}}/{}', \
                 '${{CREDENTIALS_DIRECTORY}}/{}']\n",
                github::NAME_A,
                github::NAME_B
            )
        }
    };
    let mut config = format!("[reply]\n{credentials}api_origin = '{origin}'\n{lifecycle}\n");
    if case == "default command preferences" {
        config.push_str("[cmds.reply]\njson = true\nmention = true\n");
    }
    write(sandbox.dir, "vk/config.toml", &config, 0o600)?;
    Ok(command)
}

/// Make every file private before the executable can open it.
pub(super) fn write(dir: &Dir, file: &str, body: &str, mode: u32) -> io::Result<()> {
    #[cfg(not(unix))]
    let _ = mode;
    dir.write(file, body)?;
    #[cfg(unix)]
    {
        use cap_std::fs::{Permissions, PermissionsExt};
        dir.set_permissions(file, Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// Only Unix scenarios invoke a shell stand-in.
#[cfg(not(unix))]
fn fake_gh(_: &Dir, _: &mut Command, _: &str) -> io::Result<()> {
    Err(io::Error::other("requires Unix"))
}

/// The child exits unsuccessfully on any leaked setting, home or host mismatch.
#[cfg(unix)]
fn fake_gh(dir: &Dir, command: &mut Command, case: &str) -> io::Result<()> {
    use nix::unistd::{Uid, User};
    use std::fmt::Write;
    let account = User::from_uid(Uid::effective())
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("no executing account"))?;
    let home = account
        .dir
        .to_str()
        .ok_or_else(|| io::Error::other("non-UTF-8 home"))?;
    write(dir, "home", &format!("{home}\n"), 0o600)?;
    let mut script = String::from(concat!(
        "#!/bin/sh\nset -eu\n",
        "IFS= read -r expected < \"$PATH/home\"\n",
        "[ \"$HOME\" = \"$expected\" ]\n",
        "[ \"$*\" = 'api user --jq .login --hostname github.com' ]\n",
        "[ -z \"${XDG_CONFIG_HOME+x}\" ]\n",
    ));
    for key in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_HOST",
        "GH_ENTERPRISE_TOKEN",
        "GH_CONFIG_DIR",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "https_proxy",
        "http_proxy",
        "all_proxy",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        command.env(key, "must-not-leak");
        writeln!(script, "[ -z \"${{{key}+x}}\" ]").map_err(io::Error::other)?;
    }
    script.push_str(if case == "a failed gh lookup" {
        "exit 1\n"
    } else {
        "echo octocat\n"
    });
    write(dir, "gh", &script, 0o700)
}

/// Keep request timeouts distinguishable from the invocation deadline.
fn timeouts(command: &mut Command, case: &str) -> &'static str {
    let stalled_denial = case == "preflight status 403 stalled";
    if stalled_denial {
        command.args(["--http-timeout", "1"]);
    } else if case == "overflowing timeout" {
        command.args(["--http-timeout", "18446744073709551615"]);
    }
    if case.contains("stalled") && !stalled_denial {
        "1s"
    } else {
        "5s"
    }
}
