//! Bounded Git discovery shared by command and reply entry points.
//!
//! The command boundary owns the deadline and cancellation. Dropping a pending
//! lookup terminates the Git child. A regular-file read already running on a
//! blocking worker may finish independently, without dispatching any request.

use std::io::{self, Read};
use std::path::Path;
use std::process::Stdio;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use crate::fs_access;
use crate::ref_parser::{RepoInfo, parse_repo_str};

#[cfg(test)]
mod property_tests;
#[cfg(test)]
mod tests;

/// Maximum wait for one Git invocation or blocking fetch read.
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Maximum bytes per Git pipe, including diagnostic output.
const MAX_GIT_BYTES: usize = 16 * 1024;
/// A fetch can record many refs. Reject overflow before selecting a repository.
const MAX_FETCH_BYTES: usize = 1024 * 1024;

/// Discover the fetched upstream or origin in a linked worktree.
pub(crate) async fn repository_in(dir: &Path) -> io::Result<Option<String>> {
    let repo = if let Some(upstream) = fetch_repository(dir).await? {
        Some(upstream)
    } else {
        tracing::debug!("no fetched repository, consulting origin");
        origin(dir).await?
    };
    Ok(repo.map(|repo| format!("{}/{}", repo.owner, repo.name)))
}

/// Read a fetched upstream if one is present.
pub(crate) async fn fetch_repository(dir: &Path) -> io::Result<Option<RepoInfo>> {
    let GitOutput::Value(path) = git(dir, Query::FetchPath).await? else {
        return Ok(None);
    };
    let path = dir.join(path);
    bounded_read(tokio::task::spawn_blocking(move || fetch_head(&path))).await??
}

/// Limit the caller's wait even when a filesystem operation cannot be cancelled.
async fn bounded_read<T>(read: impl Future<Output = T>) -> io::Result<T> {
    tokio::time::timeout(DEADLINE, read).await.map_err(|_| {
        tracing::debug!(deadline = ?DEADLINE, category = "timeout", "FETCH_HEAD read timed out");
        io::Error::new(io::ErrorKind::TimedOut, "FETCH_HEAD read timed out")
    })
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
    Ok(text
        .lines()
        .filter_map(fetch_remote)
        .find_map(remote_repository))
}

/// Keep the complete remote, including spaces in a local path.
///
/// For example, a branch description followed by `./local github.com:a/b`
/// names a local path. A fetch of HEAD can omit the ref description entirely;
/// a pull ref uses a canonical quoted `refs/` name. Ambiguous local paths are
/// ignored so `origin` can be consulted instead.
fn fetch_remote(line: &str) -> Option<&str> {
    let description = line.splitn(3, '\t').nth(2)?;
    for prefix in ["branch '", "tag '", "remote-tracking branch '", "'"] {
        if let Some(quoted) = description.strip_prefix(prefix) {
            let (name, remote) = quoted.split_once("' of ")?;
            let is_canonical_ref = prefix != "'" || name.starts_with("refs/");
            return (is_canonical_ref && valid_fetch_ref(name) && !remote.contains("' of "))
                .then_some(remote);
        }
    }
    Some(description)
}

/// Accept a conservative subset of Git ref names in `FETCH_HEAD` descriptions.
fn valid_fetch_ref(name: &str) -> bool {
    !name.ends_with('.') && name.split('/').all(valid_fetch_segment)
}

/// Git reserves a literal lower-case `.lock` suffix on each component.
/// An apostrophe is valid because only the full delimiter ends a description.
fn valid_fetch_segment(segment: &str) -> bool {
    let is_reserved = segment.starts_with('.')
        || segment.contains("..")
        || segment.contains("@{")
        || segment.contains('/')
        || segment
            .rsplit_once('.')
            .is_some_and(|(_, suffix)| suffix == "lock");
    !segment.is_empty()
        && !is_reserved
        && segment.bytes().all(|byte| {
            !matches!(
                byte,
                0..=b' ' | 127 | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\'
            )
        })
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

/// Restrict discovery to fixed read-only operations with known absence cases.
#[derive(Clone, Copy, Debug)]
enum Query {
    /// Resolve the active branch without reading the worktree directly.
    Branch,
    /// Ask Git where the current worktree records fetched refs.
    FetchPath,
    /// Resolve the configured origin, including Git URL rewrites.
    Origin,
}

impl Query {
    /// A fixed argument vector keeps reference text out of Git invocations.
    fn args(self) -> [&'static str; 3] {
        match self {
            Self::Branch => ["symbolic-ref", "--short", "HEAD"],
            Self::FetchPath => ["rev-parse", "--git-path", "FETCH_HEAD"],
            Self::Origin => ["remote", "get-url", "origin"],
        }
    }

    /// Git uses 128 for many failures. Only an explicit no-repository report
    /// means absence. Older Git also reports a missing origin with status 128.
    fn absent(self, code: Option<i32>, stderr: &[u8]) -> bool {
        if code == Some(128) && stderr.starts_with(b"fatal: not a git repository (or any ") {
            return true;
        }
        let diagnostic = stderr.trim_ascii_end();
        match (self, code) {
            (Self::Origin, Some(2)) => diagnostic == b"error: No such remote 'origin'",
            (Self::Origin, Some(128)) => diagnostic == b"fatal: No such remote 'origin'",
            _ => false,
        }
    }
}

/// Distinguish the two normal reasons for an absent branch from process errors.
pub(crate) enum GitOutput {
    /// A successful, single-line answer.
    Value(String),
    /// No checkout or remote exists for the query.
    Missing,
    /// A checkout exists but HEAD names a commit directly.
    Detached,
}

/// Drain both pipes concurrently to prevent one full pipe blocking the other.
async fn git(dir: &Path, query: Query) -> io::Result<GitOutput> {
    tokio::time::timeout(DEADLINE, git_with_deadline(dir, query))
        .await
        .map_err(|_| {
            tracing::debug!(?query, deadline = ?DEADLINE, category = "timeout", "Git discovery timed out");
            io::Error::new(io::ErrorKind::TimedOut, "Git discovery timed out")
        })?
}

/// Spawn and drain one fixed Git query; cancellation kills its child.
async fn git_with_deadline(dir: &Path, query: Query) -> io::Result<GitOutput> {
    let started = tokio::time::Instant::now();
    let mut command = Command::new("git");
    // Unit fixtures select their checkout by path. Only the production binary
    // should respect repository overrides inherited from its caller.
    #[cfg(test)]
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default());
    let mut child = command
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
    tracing::debug!(?query, status = ?status.code(), elapsed = ?started.elapsed(), "Git query finished");
    if query.absent(status.code(), &diagnostic) {
        return Ok(GitOutput::Missing);
    }
    if let (Query::Branch, Some(128), b"fatal: ref HEAD is not a symbolic ref") =
        (query, status.code(), diagnostic.trim_ascii_end())
    {
        return Ok(GitOutput::Detached);
    }
    if !status.success() {
        return Err(io::Error::other(format!(
            "Git discovery failed for {query:?}"
        )));
    }
    let text = std::str::from_utf8(&output).map_err(|_| io::ErrorKind::InvalidData)?;
    let value = text.trim_end_matches(['\r', '\n']);
    if value.is_empty() || value.contains(['\r', '\n']) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(GitOutput::Value(value.to_owned()))
}

/// Read the current branch, preserving failures distinct from detached HEAD.
pub(crate) async fn current_branch(dir: &Path) -> io::Result<GitOutput> {
    git(dir, Query::Branch).await
}

/// Read a configured origin when Git reports one.
pub(crate) async fn origin(dir: &Path) -> io::Result<Option<RepoInfo>> {
    let GitOutput::Value(url) = git(dir, Query::Origin).await? else {
        return Ok(None);
    };
    Ok(remote_repository(&url))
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
