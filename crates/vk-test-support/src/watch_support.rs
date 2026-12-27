//! Shared harness for `vk watch` process tests.
//!
//! Each test runs the real binary in a sandbox: an empty home directory, a
//! cleared environment, and no user configuration. The sandbox guarantees
//! that a developer's own token or host configuration cannot leak into a
//! test, and that a test can never reach GitHub with real credentials.

use std::io;
use std::path::Path;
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

/// The process stream containing the requested JSON document.
#[derive(Clone, Copy)]
enum OutputStream {
    /// Standard output carries successful watch results.
    Stdout,
    /// Standard error carries machine-readable diagnostics.
    Stderr,
}

impl WatchRun {
    /// Require a single JSON line on the selected output stream.
    fn parse_document(&self, source: OutputStream) -> io::Result<serde_json::Value> {
        let stream = match source {
            OutputStream::Stdout => &self.stdout,
            OutputStream::Stderr => &self.stderr,
        };
        if stream.matches('\n').count() != 1 || !stream.ends_with('\n') {
            return Err(io::Error::other("expected one newline-terminated document"));
        }
        serde_json::from_str(stream).map_err(io::Error::other)
    }

    /// Collect what a finished `vk` process produced.
    ///
    /// # Errors
    ///
    /// Returns an error when the process was killed by a signal or wrote invalid UTF-8.
    pub fn from_output(output: Output) -> io::Result<Self> {
        let Output {
            status,
            stdout,
            stderr,
        } = output;
        Ok(Self {
            code: status
                .code()
                .ok_or_else(|| io::Error::other("vk terminated without an exit code"))?,
            stdout: String::from_utf8(stdout).map_err(io::Error::other)?,
            stderr: String::from_utf8(stderr).map_err(io::Error::other)?,
        })
    }

    /// Parse stdout as exactly one JSON document followed by a newline.
    ///
    /// # Errors
    ///
    /// Returns an error when stdout is not one newline-terminated JSON document.
    pub fn stdout_document(&self) -> io::Result<serde_json::Value> {
        self.parse_document(OutputStream::Stdout)
    }

    /// Parse stderr as exactly one JSON document followed by a newline.
    ///
    /// # Errors
    ///
    /// Returns an error when stderr is not one newline-terminated JSON document.
    pub fn stderr_document(&self) -> io::Result<serde_json::Value> {
        self.parse_document(OutputStream::Stderr)
    }
}

impl WatchSandbox {
    /// Create an empty sandbox.
    ///
    /// # Errors
    ///
    /// Returns an error when the temporary directory cannot be created.
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            home: tempfile::tempdir()?,
            env: Vec::new(),
        })
    }

    /// Set an environment variable for later invocations.
    pub fn set_env(&mut self, key: &str, value: &str) {
        self.env.push((key.to_owned(), value.to_owned()));
    }

    /// The sandbox's home directory.
    #[must_use]
    pub fn home(&self) -> &Path {
        self.home.path()
    }

    /// Build the `vk` command for `arguments` inside the sandbox.
    ///
    /// # Errors
    ///
    /// Returns an error when the binary cannot be located.
    pub fn command(&self, arguments: &[&str]) -> io::Result<Command> {
        let mut command = Command::cargo_bin("vk").map_err(io::Error::other)?;
        command
            .env_clear()
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .current_dir(self.home())
            .args(arguments);
        Ok(command)
    }

    /// Run `vk` with `arguments` inside the sandbox.
    ///
    /// # Errors
    ///
    /// Returns an error when the binary cannot be started or is killed by a signal.
    pub fn run(&self, arguments: &[&str]) -> io::Result<WatchRun> {
        WatchRun::from_output(self.command(arguments)?.output()?)
    }
}

#[cfg(test)]
mod tests {
    //! Verify that whitespace accepted by JSON does not hide framing failures.

    use super::{OutputStream, WatchRun};

    #[test]
    fn internal_newline_cannot_replace_a_terminator() {
        let run = WatchRun {
            code: 0,
            stdout: "\n{}".to_owned(),
            stderr: "{}\n".to_owned(),
        };
        assert!(
            run.parse_document(OutputStream::Stdout).is_err(),
            "a leading newline cannot terminate the document"
        );
        assert!(
            run.parse_document(OutputStream::Stderr).is_ok(),
            "one terminated object must parse"
        );
    }
}
