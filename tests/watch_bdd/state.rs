//! State shared by the steps of one `vk watch` scenario.

use super::stub_github::StubGitHub;
use super::watch_support::{WatchRun, WatchSandbox};

/// Mutable state shared by the steps of one scenario.
pub struct World {
    /// Sandbox the binary runs in.
    pub sandbox: WatchSandbox,
    /// Result of the most recent invocation.
    pub run: Option<WatchRun>,
    /// Stand-in for the GitHub API, started by the first step that needs it.
    pub github: Option<StubGitHub>,
    /// The command description a context step selected for later steps.
    pub described: Option<serde_json::Value>,
}

impl World {
    /// An empty sandbox with nothing run and no GitHub stand-in.
    pub fn new() -> Self {
        Self {
            sandbox: WatchSandbox::new(),
            run: None,
            github: None,
            described: None,
        }
    }

    /// Run `vk` with whitespace-separated `arguments`.
    pub fn invoke(&mut self, arguments: &[&str]) {
        self.run = Some(self.sandbox.run(arguments));
    }

    /// The GitHub stand-in, started and configured on first use.
    ///
    /// # Errors
    ///
    /// Returns listener binding and address errors during lazy startup.
    pub fn github(&mut self) -> std::io::Result<&StubGitHub> {
        if self.github.is_none() {
            let github = StubGitHub::start()?;
            github.configure(&self.sandbox);
            self.github = Some(github);
        }
        self.github
            .as_ref()
            .ok_or_else(|| std::io::Error::other("watch stub was not initialized"))
    }

    /// The GitHub stand-in a Given step started.
    pub fn started_github(&self) -> &StubGitHub {
        self.github
            .as_ref()
            .expect("a Given step started the GitHub stand-in first")
    }

    /// The most recent invocation.
    pub fn last_run(&self) -> &WatchRun {
        self.run.as_ref().expect("a When step ran vk first")
    }

    /// Parse the most recent run's stdout as JSON Lines.
    pub fn stdout_records(&self) -> Vec<serde_json::Value> {
        self.last_run()
            .stdout
            .lines()
            .map(|line| serde_json::from_str(line).expect("each stdout line is one JSON document"))
            .collect()
    }
}
