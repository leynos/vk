//! Shared harness for `vk watch` process tests.
//!
//! Each test runs the real binary in a sandbox: an empty home directory, a
//! cleared environment, and no user configuration. The sandbox guarantees
//! that a developer's own token or host configuration cannot leak into a
//! test, and that a test can never reach GitHub with real credentials.

use std::process::{Command, Output};

use assert_cmd::cargo::CommandCargoExt;
use tempfile::TempDir;

/// A valid watch target used across the suites.
pub const PR_URL: &str = "https://github.com/leynos/example/pull/7";

/// Look up `key` in a JSON document, yielding `null` when it is absent.
#[must_use]
pub fn field<'a>(document: &'a serde_json::Value, key: &str) -> &'a serde_json::Value {
    document.get(key).unwrap_or(&serde_json::Value::Null)
}

/// An isolated home directory and environment for one test.
pub struct WatchSandbox {
    /// Temporary home; removed when the sandbox drops.
    home: TempDir,
    /// Extra environment variables for the child process.
    env: Vec<(String, String)>,
}

/// What one `vk watch` invocation produced.
#[derive(Debug)]
pub struct WatchRun {
    /// Process exit code.
    pub code: i32,
    /// Everything written to stdout.
    pub stdout: String,
    /// Everything written to stderr.
    pub stderr: String,
}

impl WatchRun {
    /// Parse stderr as exactly one JSON document followed by a newline.
    ///
    /// # Panics
    ///
    /// Panics when stderr is not one newline-terminated JSON document.
    #[must_use]
    pub fn stderr_document(&self) -> serde_json::Value {
        assert_eq!(
            self.stderr.matches('\n').count(),
            1,
            "stderr must hold exactly one line: {:?}",
            self.stderr
        );
        serde_json::from_str(&self.stderr).expect("stderr must be one JSON document")
    }
}

impl WatchSandbox {
    /// Create an empty sandbox.
    ///
    /// # Panics
    ///
    /// Panics when the temporary directory cannot be created.
    #[must_use]
    pub fn new() -> Self {
        Self {
            home: tempfile::tempdir().expect("create sandbox home"),
            env: Vec::new(),
        }
    }

    /// Set an environment variable for later invocations.
    pub fn set_env(&mut self, key: &str, value: &str) {
        self.env.push((key.to_owned(), value.to_owned()));
    }

    /// Run `vk` with `arguments` inside the sandbox.
    ///
    /// # Panics
    ///
    /// Panics when the binary cannot be started or is killed by a signal.
    #[must_use]
    pub fn run(&self, arguments: &[&str]) -> WatchRun {
        let mut command = Command::cargo_bin("vk").expect("locate vk binary");
        command
            .env_clear()
            .env("HOME", self.home.path())
            .env("XDG_CONFIG_HOME", self.home.path().join(".config"))
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .current_dir(self.home.path())
            .args(arguments);
        let Output {
            status,
            stdout,
            stderr,
        } = command.output().expect("run vk");
        WatchRun {
            code: status.code().expect("vk exits with a code"),
            stdout: String::from_utf8(stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(stderr).expect("stderr is UTF-8"),
        }
    }
}

impl Default for WatchSandbox {
    fn default() -> Self {
        Self::new()
    }
}
