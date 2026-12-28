//! Shared Git fixtures and loopback HTTP support for end-to-end tests.

use anyhow::Context as _;
use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde_json::Value;
use std::io;
use std::path::Path;

#[path = "../utils/mod.rs"]
pub mod utils;

#[path = "../utils/capture.rs"]
pub(super) mod capture;
#[path = "../utils/command.rs"]
mod command;
#[path = "../utils/sequential.rs"]
mod sequential;

pub use super::assert_requests::set_sequential_responder_with_assert;
pub use capture::start_mitm_capture;
pub use command::vk_cmd;
pub use sequential::set_sequential_responder;
pub use utils::start_mitm;

#[path = "../support/git_fixture.rs"]
mod git_fixture;

/// A temporary Git repository with configurable `HEAD` and `FETCH_HEAD`.
pub struct GitRepoWithFetchHead {
    repo: git_fixture::GitRepoFixture,
}

/// Default `FETCH_HEAD` content pointing to a GitHub repository.
pub const DEFAULT_FETCH_HEAD: &str =
    "deadbeef\tnot-for-merge\tbranch 'main' of https://github.com/owner/repo.git";

impl GitRepoWithFetchHead {
    /// Create a repository with the requested `HEAD` and `FETCH_HEAD` contents.
    ///
    /// # Errors
    ///
    /// Returns Git initialization or fixture write errors.
    pub fn new(head_content: &str, fetch_head_content: &str) -> io::Result<Self> {
        let repo = git_fixture::GitRepoFixture::from_head_text(head_content)
            .and_then(|repo| repo.with_fetch_head(fetch_head_content))?;
        Ok(Self { repo })
    }

    /// Create a repository with the default `FETCH_HEAD` contents.
    ///
    /// # Errors
    ///
    /// Returns Git initialization or fixture write errors.
    pub fn with_head(head_content: &str) -> io::Result<Self> {
        Self::new(head_content, DEFAULT_FETCH_HEAD)
    }

    /// Access the temporary repository path.
    pub fn path(&self) -> &Path {
        self.repo.path()
    }
}

/// Load response bodies from a JSON lines transcript.
///
/// # Errors
///
/// Returns directory, read, or JSON decoding errors.
pub fn load_transcript(path: &str) -> anyhow::Result<Vec<String>> {
    let transcript = Path::new(path);
    let parent = transcript
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = transcript
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("transcript path has no file name: {path}"))?;
    let data = Dir::open_ambient_dir(parent, ambient_authority())
        .with_context(|| format!("open transcript directory {parent:?}"))?
        .read_to_string(name)
        .with_context(|| format!("read transcript {path}"))?;
    data.lines()
        .map(|line| {
            let v: Value = serde_json::from_str(line).context("decode transcript JSON line")?;
            Ok(v.get("response")
                .and_then(|r| r.as_str())
                .unwrap_or("{}")
                .to_owned())
        })
        .collect()
}

#[test]
fn malformed_transcript_reports_decode_error() {
    let dir = tempfile::tempdir().expect("create transcript directory");
    let transcript = dir.path().join("responses.jsonl");
    Dir::open_ambient_dir(dir.path(), ambient_authority())
        .expect("open transcript directory")
        .write("responses.jsonl", "not JSON\n")
        .expect("write malformed transcript");
    let error = load_transcript(transcript.to_str().expect("UTF-8 transcript path"))
        .expect_err("malformed JSON must be reported");
    assert!(
        error.to_string().contains("decode transcript JSON line"),
        "transcript decoding context must reach the caller: {error}"
    );
}

#[test]
fn invalid_head_and_duplicate_origin_report_git_errors() {
    assert!(
        GitRepoWithFetchHead::with_head("ref: refs/heads/invalid name\n").is_err(),
        "invalid Git ref must fail fixture creation"
    );
    let repo = GitRepoWithFetchHead::with_head("ref: refs/heads/main\n")
        .expect("create valid Git fixture");
    add_origin_remote(repo.path(), "https://github.com/owner/repo.git")
        .expect("create initial origin");
    assert!(
        add_origin_remote(repo.path(), "https://github.com/owner/repo.git").is_err(),
        "duplicate origin must return the Git failure"
    );
}

/// Build a default empty `comments` payload.
pub fn empty_comments_fallback() -> String {
    serde_json::json!({
        "data": {"node": {"comments": {
            "nodes": [],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}
    })
    .to_string()
}

/// Build response bodies for fork disambiguation tests.
///
/// Takes a slice of (PR number, owner name) tuples and returns:
/// - `pr_lookup_body`: JSON with multiple PRs from different forks
/// - `threads_body`: Empty threads response
/// - `reviews_body`: Empty reviews response loaded from fixture
pub fn fork_disambiguation_responses(fork_prs: &[(u64, &str)]) -> (String, String, String) {
    let nodes: Vec<serde_json::Value> = fork_prs
        .iter()
        .map(|(number, owner)| {
            serde_json::json!({
                "number": number,
                "headRepository": {
                    "owner": {"login": owner}
                }
            })
        })
        .collect();

    let pr_lookup_body = serde_json::json!({
        "data": {"repository": {"pullRequests": {
            "pageInfo": {"hasNextPage": false, "endCursor": null},
            "nodes": nodes
        }}}
    })
    .to_string();

    let threads_body = serde_json::json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}}
    })
    .to_string();

    let reviews_body = include_str!("../fixtures/reviews_empty.json").to_owned();

    (pr_lookup_body, threads_body, reviews_body)
}

/// Add an origin remote to a git repository.
///
/// # Errors
///
/// Returns process launch or Git errors.
pub fn add_origin_remote(repo_path: &Path, origin_url: &str) -> io::Result<()> {
    use std::process::Command as StdCommand;

    let status = StdCommand::new("git")
        .args(["remote", "add", "origin", origin_url])
        .current_dir(repo_path)
        .output()?;
    if !status.status.success() {
        return Err(io::Error::other(format!(
            "git remote add failed with status {}: {}",
            status.status,
            String::from_utf8_lossy(&status.stderr).trim()
        )));
    }
    Ok(())
}

/// Create a request asserter that verifies a specific PR number is selected.
///
/// Returns a closure that tracks request count and asserts the expected PR number
/// appears in the threads query (second request). This is used to verify fork
/// disambiguation selects the correct PR.
pub fn assert_pr_number_on_threads_query(
    expected_pr: u64,
) -> (
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    impl Fn(&serde_json::Value) + Send + Sync + 'static,
) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let request_count = Arc::new(AtomicUsize::new(0));
    let request_count_clone = Arc::clone(&request_count);

    let asserter = move |body: &serde_json::Value| {
        let count = request_count_clone.fetch_add(1, Ordering::SeqCst);
        // Assert on the second request (threads query) to verify correct PR was selected
        if count == 1 {
            let vars = &body["variables"];
            assert_eq!(
                vars["number"], expected_pr,
                "Should select PR #{expected_pr}"
            );
        }
    };

    (request_count, asserter)
}

#[cfg(test)]
mod shared_fixture_tests {
    //! Check that the shared Git fixture can still model origin discovery.
    use super::git_fixture::GitRepoFixture;

    #[test]
    fn git_fixture_configures_origin() {
        let fixture = GitRepoFixture::on_branch("main")
            .and_then(|repo| repo.with_origin("git@github.com:owner/repo.git"))
            .expect("configure origin in shared fixture");
        let output = std::process::Command::new("git")
            .args(["remote", "get-url", "origin"])
            .current_dir(fixture.path())
            .output()
            .expect("read origin URL");
        assert!(
            output.status.success(),
            "git should read the fixture origin"
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "git@github.com:owner/repo.git",
            "origin should retain the configured URL"
        );
    }
}
