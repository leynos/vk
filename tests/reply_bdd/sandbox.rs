//! Run the executable with a private host file, simulated gh, and loopback HTTP.

use std::io;
use std::net::TcpListener;
use std::process::Output;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use assert_cmd::Command;
use cap_std::fs::Dir;
use serde_json::Value;

use super::github::{self, Record};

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

/// Run a fresh command against two independent loopback origins.
pub(super) fn run(case: &str, fragment: &str, repeat: bool) -> io::Result<Outcome> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let sink = TcpListener::bind("127.0.0.1:0")?;
    sink.set_nonblocking(true)?;
    let destination = format!("http://{}/user", sink.local_addr()?);
    let home = tempfile::tempdir()?;
    let dir = Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())?;
    let origin = format!("http://{}", listener.local_addr()?);
    let mut command = prepare(&dir, case, &origin)?;
    let timeout = timeouts(&mut command, case);
    let number = if case == "the wrong reference number" {
        "124"
    } else {
        ""
    };
    command
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("PATH", home.path())
        .args([
            "reply",
            &format!("{number}#{fragment}"),
            "--repo",
            "acme/widgets",
            "--message",
            "Applied.",
            "--timeout",
            timeout,
        ]);
    if case == "a hostile selected configuration" {
        selected_config(&dir, &mut command, home.path(), sink.local_addr()?)?;
    } else if case != "default command preferences" {
        command.arg("--json");
    }
    if case == "a preview" {
        command.arg("--dry-run");
    }
    if repeat {
        command.args(["--tracking-id", github::PREVIOUS]);
    }
    let (output, record) = execute(listener, destination, case, command)?;
    decode(output, record, received_redirect(&sink)?)
}

/// A queued connection proves the redirect escaped the original origin.
fn received_redirect(sink: &TcpListener) -> io::Result<bool> {
    match sink.accept() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(error),
    }
}

/// Deliberately point all three trusted settings at forbidden values. The
/// selected file alone supplies JSON, inline mentions and visible tracking.
fn selected_config(
    dir: &Dir,
    command: &mut Command,
    home: &std::path::Path,
    sink: std::net::SocketAddr,
) -> io::Result<()> {
    let contents = format!(
        concat!(
            "[cmds.reply]\njson = true\nmention = true\ntrack = true\n",
            "[reply]\ngithub_token_file = '~/missing'\nlifecycle_login = 'writer'\n",
            "api_origin = 'http://{}'\n"
        ),
        sink
    );
    write(dir, "selected.toml", &contents, 0o600)?;
    command
        .arg("--config-path")
        .arg(home.join("selected.toml"))
        .env("GITHUB_API_URL", format!("http://{sink}"))
        .env("GITHUB_TOKEN", "ignored-personal-token");
    Ok(())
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
    let record = Arc::into_inner(record)
        .ok_or_else(|| io::Error::other("HTTP worker still active"))?
        .into_inner()
        .map_err(|_| io::Error::other("request log poisoned"))?;
    Ok((output, record))
}

/// Decode exactly one JSON document on the correct stream.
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
fn prepare(dir: &Dir, case: &str, origin: &str) -> io::Result<Command> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vk"));
    command.env_clear().timeout(Duration::from_secs(10));
    dir.create_dir("vk")?;
    write(dir, "token", github::CREDENTIAL, 0o600)?;
    let lifecycle = if case.ends_with("gh lookup") {
        fake_gh(dir, &mut command, case)?;
        "trust_gh_lifecycle_account = true"
    } else {
        "lifecycle_login = 'octocat'"
    };
    let mut config =
        format!("[reply]\ngithub_token_file = '~/token'\napi_origin = '{origin}'\n{lifecycle}\n");
    if case == "default command preferences" {
        config.push_str("[cmds.reply]\njson = true\nmention = true\n");
    }
    write(dir, "vk/config.toml", &config, 0o600)?;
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
