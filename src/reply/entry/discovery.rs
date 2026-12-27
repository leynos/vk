//! Fallible Git adapter for short reply references without a default repository.
//!
//! The command boundary owns the deadline and cancellation. Dropping a pending
//! lookup terminates the Git child. A regular-file read already running on a
//! blocking worker may finish independently, without dispatching any request.

use std::io::{self, Read};
use std::path::Path;
use std::process::Stdio;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::Failure;
use crate::fs_access;
use crate::ref_parser::{RepoInfo, parse_repo_str};

#[cfg(test)]
mod tests;

/// Maximum bytes per Git pipe, including diagnostic output.
const MAX_GIT_BYTES: usize = 16 * 1024;
/// A fetch can record many refs. Reject overflow before selecting a repository.
const MAX_FETCH_BYTES: usize = 1024 * 1024;

/// Discover the repository for a short reference such as `#issuecomment-42`.
/// A fresh worktree without an upstream fetch can still use its origin.
pub(super) async fn repository() -> Result<Option<String>, Failure> {
    repository_in(Path::new(".")).await.map_err(|_| {
        Failure::new(
            crate::reply::outcome::FailureClass::Failed,
            "repository_discovery_failed",
        )
    })
}

/// Consult the fetched upstream before the fork, including in linked worktrees.
async fn repository_in(dir: &Path) -> io::Result<Option<String>> {
    let Some(path) = git(dir, Query::FetchPath).await? else {
        return Ok(None);
    };
    let path = dir.join(path);
    let upstream = tokio::task::spawn_blocking(move || fetch_head(&path)).await??;
    let repo = match upstream {
        Some(repo) => Some(repo),
        None => git(dir, Query::Origin)
            .await?
            .as_deref()
            .and_then(remote_repository),
    };
    Ok(repo.map(|repo| format!("{}/{}", repo.owner, repo.name)))
}

/// Only absence or a complete file without a matching remote permits fallback.
fn fetch_head(path: &Path) -> io::Result<Option<RepoInfo>> {
    let file = match fs_access::open_file(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    let size = file
        .take(MAX_FETCH_BYTES as u64 + 1)
        .read_to_string(&mut text)?;
    if size > MAX_FETCH_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text.lines().find_map(|line| {
        let description = line.splitn(3, '\t').nth(2)?;
        let remote = description.rsplit(" of ").next()?;
        remote_repository(remote)
    }))
}

/// A branch name, a foreign URL path or a local directory can contain the
/// text github.com. Only an exact GitHub host can identify the upstream.
fn remote_repository(remote: &str) -> Option<RepoInfo> {
    let scp = remote.split_once(':').filter(|(authority, _)| {
        let host = authority
            .rsplit_once('@')
            .map_or(*authority, |(_, host)| host);
        !authority.contains('/') && host.eq_ignore_ascii_case("github.com")
    });
    let path = if let Some((_, path)) = scp {
        path.to_owned()
    } else {
        let url = url::Url::parse(remote).ok()?;
        if url.host_str() != Some("github.com") {
            return None;
        }
        url.path().strip_prefix('/')?.to_owned()
    };
    let slug = path.trim_end_matches('/');
    if slug.matches('/').count() != 1 {
        return None;
    }
    parse_repo_str(slug)
}

/// Restrict discovery to the two read-only operations with known absence cases.
#[derive(Clone, Copy)]
enum Query {
    /// Ask Git where the current worktree records fetched refs.
    FetchPath,
    /// Resolve the configured origin, including Git URL rewrites.
    Origin,
}

impl Query {
    /// A fixed argument vector keeps reference text out of Git invocations.
    fn args(self) -> [&'static str; 3] {
        match self {
            Self::FetchPath => ["rev-parse", "--git-path", "FETCH_HEAD"],
            Self::Origin => ["remote", "get-url", "origin"],
        }
    }

    /// Git uses 128 for many failures. Only an explicit no-repository report
    /// means absence. The remote command reserves status 2 for a missing remote.
    fn absent(self, code: Option<i32>, stderr: &[u8]) -> bool {
        match self {
            Self::FetchPath => {
                code == Some(128) && stderr.starts_with(b"fatal: not a git repository (or any ")
            }
            Self::Origin => code == Some(2),
        }
    }
}

/// Drain both pipes concurrently to prevent one full pipe blocking the other.
async fn git(dir: &Path, query: Query) -> io::Result<Option<String>> {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(query.args())
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let stderr = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let (output, diagnostic, status) =
        tokio::try_join!(read_stream(stdout), read_stream(stderr), child.wait())?;
    if query.absent(status.code(), &diagnostic) {
        return Ok(None);
    }
    if !status.success() {
        return Err(io::Error::other("Git discovery failed"));
    }
    let text = std::str::from_utf8(&output).map_err(|_| io::ErrorKind::InvalidData)?;
    let value = text.trim_end_matches(['\r', '\n']);
    if value.is_empty() || value.contains(['\r', '\n']) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(value.to_owned()))
}

/// Read one byte beyond the limit to distinguish a full stream from overflow.
async fn read_stream(stream: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let size = stream
        .take(MAX_GIT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if size > MAX_GIT_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}
