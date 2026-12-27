//! State shared by the steps of one `vk watch` scenario.

use super::stub_github::StubGitHub;
use super::watch_support::{WatchRun, WatchSandbox};
use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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
    /// Release a scripted stream close after the first progress record.
    pub stream_close_gate: Option<Arc<AtomicBool>>,
}

impl World {
    /// An empty sandbox with nothing run and no GitHub stand-in.
    pub fn new() -> Self {
        Self {
            sandbox: WatchSandbox::new().expect("create watch sandbox"),
            run: None,
            github: None,
            described: None,
            stream_close_gate: None,
        }
    }

    /// Run `vk` with whitespace-separated `arguments`.
    pub fn invoke(&mut self, arguments: &[&str]) {
        self.run = Some(self.stream_close_gate.as_ref().map_or_else(
            || self.sandbox.run(arguments).expect("run vk watch"),
            |gate| self.run_until_started(arguments, gate),
        ));
    }

    /// Release a scripted disconnect after the command flushes its first record.
    fn run_until_started(&self, arguments: &[&str], gate: &AtomicBool) -> WatchRun {
        let mut child = self
            .sandbox
            .command(arguments)
            .expect("locate vk")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start vk watch");
        let stdout = child.stdout.take().expect("capture watch stdout");
        let mut reader = BufReader::new(stdout);
        let mut bytes = Vec::new();
        let first_read = reader.read_until(b'\n', &mut bytes);
        let first_record = serde_json::from_slice::<serde_json::Value>(&bytes);
        // Release even when the first record is bad so the child can finish.
        gate.store(true, Ordering::SeqCst);
        let remaining = reader.read_to_end(&mut bytes);
        let mut output = child.wait_with_output().expect("wait for vk watch");
        first_read.expect("read the first progress line");
        remaining.expect("read remaining progress lines");
        let record = first_record.expect("the first progress line is JSON");
        assert_eq!(
            (record.get("event"), record.get("transport")),
            (
                Some(&serde_json::json!("started")),
                Some(&serde_json::json!("sse"))
            ),
            "the stream remains attached through the first record: {record}"
        );
        output.stdout = bytes;
        WatchRun::from_output(output).expect("decode watch output")
    }

    /// The GitHub stand-in, started and configured on first use.
    pub fn github(&mut self) -> &StubGitHub {
        let sandbox = &self.sandbox;
        self.github.get_or_insert_with(|| {
            let github = StubGitHub::start().expect("start GitHub stub");
            github.configure(sandbox).expect("configure watch host");
            github
        })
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
