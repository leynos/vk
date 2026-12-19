//! Determine the lifecycle account independently of the posting credential.

use std::process::Stdio;

use ortho_config::EnvSource;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::time::{Instant, timeout_at};

use super::super::valid_login;

/// No trusted login was returned by the operating system or GitHub CLI.
const UNAVAILABLE: &str = "lifecycle_identity_unavailable";

/// Explicit overrides short-circuit the lookup, even if trust was also granted.
pub(super) async fn resolve(
    configured: Option<String>,
    is_trusted: bool,
    env: &impl EnvSource,
    deadline: Instant,
) -> Result<String, &'static str> {
    if let Some(name) = configured {
        return checked(&name).map(str::to_owned);
    }
    if !is_trusted {
        return Err("lifecycle_identity_untrusted");
    }
    let mut command = Command::new("gh");
    command
        .args(["api", "user", "--jq", ".login", "--hostname", "github.com"])
        .env_clear()
        .env(
            "PATH",
            env.get("PATH")
                .filter(|p| !p.is_empty())
                .ok_or(UNAVAILABLE)?,
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    timeout_at(deadline, account_home(&mut command, env))
        .await
        .map_err(|_| "timeout")??;
    run(&mut command, deadline).await
}

/// Consult the password database directly. Home-directory convenience APIs
/// generally honour inherited HOME, which would select an arbitrary gh login.
#[cfg(unix)]
async fn account_home(command: &mut Command, _: &impl EnvSource) -> Result<(), &'static str> {
    use nix::unistd::{Uid, User};

    let account = tokio::task::spawn_blocking(|| User::from_uid(Uid::effective()))
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?
        .filter(|user| user.dir.is_absolute())
        .ok_or(UNAVAILABLE)?;
    command.env("HOME", account.dir);
    Ok(())
}

/// The production environment adapter resolves these Windows known folders
/// from the current account, independently of inherited profile variables.
#[cfg(windows)]
async fn account_home(command: &mut Command, env: &impl EnvSource) -> Result<(), &'static str> {
    let home = env
        .home_fallback()
        .filter(|p| p.is_absolute())
        .ok_or(UNAVAILABLE)?;
    let roaming = env
        .config_dir_fallback()
        .filter(|p| p.is_absolute())
        .ok_or(UNAVAILABLE)?;
    command
        .env("HOME", &home)
        .env("USERPROFILE", home)
        .env("APPDATA", roaming);
    Ok(())
}

/// No independent account directory is available on another platform.
#[cfg(not(any(unix, windows)))]
async fn account_home(_: &mut Command, _: &impl EnvSource) -> Result<(), &'static str> {
    Err(UNAVAILABLE)
}

/// Bound the read, wait and cleanup by the original command deadline.
async fn run(command: &mut Command, deadline: Instant) -> Result<String, &'static str> {
    if Instant::now() >= deadline {
        return Err("timeout");
    }
    let mut child = command.spawn().map_err(|_| UNAVAILABLE)?;
    let result = timeout_at(deadline, read_login(&mut child))
        .await
        .unwrap_or(Err("timeout"));
    if result.is_err() {
        // Start termination even if no time remains to reap the child.
        let _ = child.start_kill();
        let _ = timeout_at(deadline, child.wait()).await;
    }
    result
}

/// Reading one byte beyond the maximum distinguishes truncation from EOF.
async fn read_login(child: &mut Child) -> Result<String, &'static str> {
    let stdout = child.stdout.take().ok_or(UNAVAILABLE)?;
    let mut bytes = Vec::new();
    let count = stdout
        .take(1025)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if count > 1024 || !child.wait().await.map_err(|_| UNAVAILABLE)?.success() {
        return Err(UNAVAILABLE);
    }
    parse_output(&bytes).map(str::to_owned)
}

/// Strip exactly one newline. Additional lines are malformed even if blank.
pub(super) fn parse_output(bytes: &[u8]) -> Result<&str, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| UNAVAILABLE)?;
    let name = text.strip_suffix('\n').unwrap_or(text);
    if name.is_empty() {
        return Err(UNAVAILABLE);
    }
    checked(name)
}

/// A missing JSON field can be rendered as the literal text `null` by jq.
fn checked(name: &str) -> Result<&str, &'static str> {
    if name == "null" || !valid_login(name) {
        return Err("invalid_lifecycle_login");
    }
    Ok(name)
}
