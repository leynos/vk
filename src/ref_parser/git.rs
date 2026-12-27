//! Git repository detection helpers.
//!
//! Provides functions for detecting repository information from git state,
//! including current branch, origin remote URL, and `FETCH_HEAD`.

use std::path::Path;
use std::process::Command;

use super::{RepoInfo, parse_repo_str};

/// Parse a GitHub remote, never a local path that resembles `owner/repo`.
fn parse_github_remote(remote: &str) -> Option<RepoInfo> {
    let has_github_authority = remote.contains("://")
        || remote.starts_with("git@github.com:")
        || remote.starts_with("github.com:");
    has_github_authority
        .then(|| parse_repo_str(remote))
        .flatten()
}

/// Extract the current branch name using `git symbolic-ref --short HEAD`.
///
/// This works with worktrees, linked gitdirs, and unborn branches where `.git`
/// may be a file rather than a directory. Returns `None` outside a Git
/// repository, in detached HEAD state, or if the command fails.
///
/// When `dir` is `Some`, runs git in that directory; otherwise uses the current
/// working directory.
pub(crate) fn current_branch_impl(dir: Option<&Path>) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.args(["symbolic-ref", "--short", "HEAD"]);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        // Fails on detached HEAD or outside a git repo
        return None;
    }
    let branch = String::from_utf8(output.stdout).ok()?;
    Some(branch.trim().to_string())
}

/// Keep the complete remote, including spaces in a local path.
///
/// For example, a branch description followed by `./local github.com:a/b`
/// names a local path. A fetch of HEAD can omit the ref description entirely;
/// other refs use a quoted name without a `branch` or `tag` prefix.
fn fetch_remote(line: &str) -> Option<&str> {
    let description = line.splitn(3, '\t').nth(2)?;
    let named_ref = ["branch '", "tag '", "remote-tracking branch '", "'"]
        .iter()
        .any(|prefix| description.starts_with(prefix));
    if named_ref {
        description.split_once("' of ").map(|(_, remote)| remote)
    } else {
        Some(description)
    }
}

/// Extract repository information from `FETCH_HEAD`.
///
/// Uses `git rev-parse --git-path FETCH_HEAD` to find the file, which works
/// with worktrees and linked gitdirs, then parses the first GitHub URL that
/// `git fetch` wrote.
///
/// When `dir` is `Some`, runs git in that directory and resolves paths relative
/// to it; otherwise uses the current working directory.
pub(crate) fn repo_from_fetch_head_impl(dir: Option<&Path>) -> Option<RepoInfo> {
    let mut cmd = Command::new("git");
    cmd.args(["rev-parse", "--git-path", "FETCH_HEAD"]);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let rel_path = String::from_utf8(output.stdout).ok()?;
    // git rev-parse --git-path returns a path relative to the working directory
    let full_path = dir.map_or_else(
        || std::path::PathBuf::from(rel_path.trim()),
        |d| d.join(rel_path.trim()),
    );
    let content = crate::fs_access::read_to_string(&full_path).ok()?;
    // FETCH_HEAD prefixes the remote with the object ID and ref description.
    content
        .lines()
        .filter_map(fetch_remote)
        .find_map(parse_github_remote)
}

/// Extract repository information from the `origin` remote URL.
///
/// Uses `git remote get-url origin`, which identifies the user's fork when
/// working on a fork. Returns `None` if `origin` is not configured or is not a
/// GitHub URL.
///
/// When `dir` is `Some`, runs git in that directory; otherwise uses the current
/// working directory.
pub(crate) fn repo_from_origin_impl(dir: Option<&Path>) -> Option<RepoInfo> {
    let mut cmd = Command::new("git");
    cmd.args(["remote", "get-url", "origin"]);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let url = String::from_utf8(output.stdout).ok()?;
    parse_github_remote(url.trim())
}
