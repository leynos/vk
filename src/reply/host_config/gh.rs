//! Resolve the OS account and run a bounded, isolated GitHub CLI lookup.
//!
//! Only the host configuration adapter supplies this operation to the
//! lifecycle policy. The policy decides whether it may run.

use std::process::Stdio;

use ortho_config::EnvSource;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::time::{Instant, timeout_at};

/// No trusted login was returned by the operating system or GitHub CLI.
const UNAVAILABLE: &str = "lifecycle_identity_unavailable";

/// Obtain the active login from the executing account's GitHub CLI.
pub(in crate::reply) async fn lookup(
    env: &impl EnvSource,
    deadline: Instant,
    now: fn() -> Instant,
) -> Result<String, &'static str> {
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
    run(&mut command, deadline, now).await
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
async fn run(
    command: &mut Command,
    deadline: Instant,
    now: impl FnOnce() -> Instant,
) -> Result<String, &'static str> {
    if now() >= deadline {
        return Err("timeout");
    }
    let mut child = command.spawn().map_err(|_| UNAVAILABLE)?;
    let result = timeout_at(deadline, read_login(&mut child))
        .await
        .unwrap_or(Err("timeout"));
    if result.is_err() {
        // Start termination even if no time remains to reap the child.
        let _completion = child.start_kill();
        let _timeout_result = timeout_at(deadline, child.wait()).await;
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
    Ok(name)
}

#[cfg(test)]
mod tests {
    //! A deadline reached during account discovery must prevent process startup.
    use super::*;

    #[tokio::test]
    async fn expired_lookup_stops_before_spawn() {
        let deadline = Instant::now() + std::time::Duration::from_secs(60);
        let mut command = Command::new("nonexistent-vk-test-gh");
        assert_eq!(
            run(&mut command, deadline, || deadline).await,
            Err("timeout"),
            "spawning the missing program would have returned unavailable"
        );
    }
}
