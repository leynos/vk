//! Shared helpers for the App-authentication process tests.

use std::io;
use std::path::Path;
use std::process::Command as StdCommand;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde_json::{Value, json};

use crate::stub_github::{STUB_TOKEN, StubGitHub};
use crate::watch_support::{WatchRun, WatchSandbox};

/// A sandbox whose host configuration points at a running stub.
pub(super) struct Harness {
    /// Sandbox the binary runs in.
    pub(super) sandbox: WatchSandbox,
    /// Stand-in for the GitHub API.
    pub(super) github: StubGitHub,
}

impl Harness {
    /// Start a stub and configure a fresh sandbox to trust it.
    ///
    /// # Panics
    ///
    /// Panics when the sandbox or stub server cannot be created.
    #[must_use]
    pub(super) fn new() -> Self {
        let sandbox = WatchSandbox::new();
        let github = StubGitHub::start();
        github.configure(&sandbox);
        Self { sandbox, github }
    }

    /// Run `vk` with `arguments` in the sandbox.
    ///
    /// # Panics
    ///
    /// Panics when the binary cannot be started or is killed by a signal.
    #[must_use]
    pub(super) fn run(&self, arguments: &[&str]) -> WatchRun {
        self.sandbox.run(arguments)
    }
}

/// Assert `text` contains no App credential recorded by the stub.
///
/// The stub records the JWTs presented for installation lookup and token
/// exchange, so each minted JWT is checked alongside the installation token
/// and private-key marker.
///
/// # Panics
///
/// Panics when `text` contains a recorded JWT, the installation token, or key
/// material.
pub(super) fn assert_no_app_secrets(harness: &Harness, text: &str) {
    let requests = harness.github.requests();
    let jwts: Vec<String> = requests
        .iter()
        .filter_map(|request| {
            request
                .authorization
                .strip_prefix("Bearer ")
                .map(str::to_owned)
        })
        .filter(|token| token.split('.').count() == 3)
        .collect();
    if !requests.is_empty() {
        assert!(
            !jwts.is_empty(),
            "the stub records the minted App JWT for credential checks"
        );
    }
    assert!(
        !text.contains(STUB_TOKEN)
            && !text.contains("PRIVATE KEY")
            && jwts.iter().all(|jwt| !text.contains(jwt)),
        "App credentials must not appear in output or transcript"
    );
}

/// Read the file at `path` as UTF-8 text through its parent capability.
pub(super) fn read_file(path: &Path) -> io::Result<String> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} does not name a file", path.display()),
        )
    })?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Dir::open_ambient_dir(parent, ambient_authority())?.read_to_string(name)
}

/// An empty issue response.
#[must_use]
pub(super) fn issue_body(title: &str, body: &str) -> Value {
    json!({
        "data": {
            "repository": {
                "issue": { "title": title, "body": body }
            }
        }
    })
}

/// A pull-request connection to return empty.
#[derive(Clone, Copy)]
pub(super) enum EmptyPage {
    /// The `reviewThreads` connection.
    Threads,
    /// The `reviews` connection.
    Reviews,
}

/// An empty pull-request page for `page`.
#[must_use]
pub(super) fn empty_page(page: EmptyPage) -> Value {
    let connection = match page {
        EmptyPage::Threads => "reviewThreads",
        EmptyPage::Reviews => "reviews",
    };
    let mut pull_request = serde_json::Map::new();
    pull_request.insert(
        connection.to_owned(),
        json!({
            "nodes": [],
            "pageInfo": { "hasNextPage": false, "endCursor": null }
        }),
    );
    json!({
        "data": {
            "repository": {
                "pullRequest": Value::Object(pull_request)
            }
        }
    })
}

/// A branch lookup page returning one candidate from `owner`.
#[must_use]
pub(super) fn branch_pr_page(number: u64, owner: &str, next_cursor: Option<&str>) -> Value {
    json!({
        "data": {
            "repository": {
                "pullRequests": {
                    "nodes": [{
                        "number": number,
                        "headRepository": { "owner": { "login": owner } }
                    }],
                    "pageInfo": {
                        "hasNextPage": next_cursor.is_some(),
                        "endCursor": next_cursor
                    }
                }
            }
        }
    })
}

/// A branch lookup returning pull request 7 from the checkout's owner.
#[must_use]
pub(super) fn branch_pr(number: u64) -> Value {
    branch_pr_page(number, "leynos", None)
}

/// Parse every GraphQL request body sent to the stub.
#[must_use]
pub(super) fn graphql_bodies(harness: &Harness) -> Vec<Value> {
    harness
        .github
        .requests()
        .into_iter()
        .filter(|request| request.path == "/graphql")
        .filter_map(|request| serde_json::from_str::<Value>(&request.body).ok())
        .collect()
}

/// A thread lookup containing comment 123 in thread `PRRT_1`.
#[must_use]
pub(super) fn comment_thread() -> Value {
    json!({
        "data": {
            "repository": {
                "pullRequest": {
                    "reviewThreads": {
                        "pageInfo": { "endCursor": null, "hasNextPage": false },
                        "nodes": [{
                            "id": "PRRT_1",
                            "comments": {
                                "nodes": [{ "fullDatabaseId": "123" }],
                                "pageInfo": { "endCursor": null, "hasNextPage": false }
                            }
                        }]
                    }
                }
            }
        }
    })
}

/// The token-exchange request made against the stub.
fn token_exchange(harness: &Harness) -> Value {
    let request = harness
        .github
        .requests()
        .into_iter()
        .find(|request| request.path.ends_with("/access_tokens"))
        .expect("a token exchange request");
    serde_json::from_str(&request.body).expect("token exchange body is JSON")
}

/// Assert the exact scope of the token request.
///
/// # Panics
///
/// Panics when the token exchange is missing or its scope differs.
pub(super) fn assert_scope(harness: &Harness, expected_permissions: &Value) {
    assert_eq!(
        token_exchange(harness),
        json!({
            "repositories": ["example"],
            "permissions": expected_permissions
        }),
        "the token is narrowed to one repository and this command's permissions"
    );
}

/// Assert that GraphQL requests were made and every one presented the stub
/// installation token.
///
/// # Panics
///
/// Panics when no GraphQL request was made or one used another credential.
pub(super) fn assert_graphql_used_installation_token(harness: &Harness) {
    let requests = harness.github.requests();
    let graphql: Vec<_> = requests
        .iter()
        .filter(|request| request.path == "/graphql")
        .collect();
    assert!(!graphql.is_empty(), "at least one GraphQL request was made");
    assert!(
        graphql
            .iter()
            .all(|request| request.authorization == format!("Bearer {STUB_TOKEN}")),
        "every GraphQL request presents the installation token: {graphql:?}"
    );
}

/// Assert that one `ResolveReviewThreadMutation` was sent for `thread_id`.
///
/// # Panics
///
/// Panics when the mutation is absent, repeated, or names another thread.
pub(super) fn assert_resolve_mutation_sent(harness: &Harness, thread_id: &str) {
    const OPERATION: &str = "ResolveReviewThreadMutation";
    let mutations: Vec<Value> = harness
        .github
        .requests()
        .into_iter()
        .filter(|request| request.path == "/graphql")
        .filter_map(|request| serde_json::from_str::<Value>(&request.body).ok())
        .filter(|body| body.get("operationName") == Some(&json!(OPERATION)))
        .collect();
    assert_eq!(
        mutations.len(),
        1,
        "exactly one {OPERATION} request is sent: {mutations:?}"
    );
    assert_eq!(
        mutations
            .first()
            .and_then(|body| body.pointer("/variables/id")),
        Some(&json!(thread_id)),
        "the mutation names the located thread: {mutations:?}"
    );
}

/// Create a tiny git checkout in the sandbox so branch auto-detection works.
///
/// # Panics
///
/// Panics when `git` cannot be run or a setup command fails.
pub(super) fn init_git_checkout(sandbox: &WatchSandbox) {
    let run = |arguments: &[&str]| {
        let status = StdCommand::new("git")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .args(arguments)
            .current_dir(sandbox.home())
            .status()
            .expect("run git");
        assert!(status.success(), "git {arguments:?} failed");
    };
    run(&["-c", "init.defaultBranch=main", "init"]);
    run(&["symbolic-ref", "HEAD", "refs/heads/feature"]);
    run(&[
        "remote",
        "add",
        "origin",
        "https://github.com/leynos/example.git",
    ]);
}
