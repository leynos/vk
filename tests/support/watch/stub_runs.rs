//! Scripted workflow run reads for the GitHub stand-in.
//!
//! A watch reads a run in two requests: the run, then the jobs of the
//! attempt the run reported. A scripted read answers both, so the jobs a
//! test sees always belong to the run reply that preceded them.

use std::collections::VecDeque;

use serde_json::json;

/// The two replies that make up one read of a run.
pub(crate) struct RunRead {
    /// Body of the run reply.
    pub(crate) run: String,
    /// Body of the jobs reply.
    pub(crate) jobs: String,
}

/// Scripted reads of one workflow run; the last one repeats.
#[derive(Default)]
pub(crate) struct RunScript {
    /// Reads not yet started.
    pub(crate) reads: VecDeque<RunRead>,
    /// Jobs belonging to the run reply given most recently.
    current_jobs: Option<String>,
}

/// Whether `path` reads a workflow run or its jobs.
pub(super) fn is_run_path(path: &str) -> bool {
    path.starts_with("/repos/") && path.contains("/actions/runs/")
}

impl RunScript {
    /// Answer a request for the run or for its jobs.
    pub(super) fn answer(&mut self, path: &str) -> (u16, String) {
        let body = if path.contains("/jobs") {
            self.current_jobs.clone()
        } else {
            self.next_run()
        };
        body.map_or_else(
            || (500, json!({ "message": "no run scripted" }).to_string()),
            |body| (200, body),
        )
    }

    /// Start the next scripted read and return its run reply.
    fn next_run(&mut self) -> Option<String> {
        // The last read repeats, so a test scripts only the states it
        // cares about.
        let read = if self.reads.len() > 1 {
            self.reads.pop_front()?
        } else {
            let last = self.reads.front()?;
            RunRead {
                run: last.run.clone(),
                jobs: last.jobs.clone(),
            }
        };
        self.current_jobs = Some(read.jobs);
        Some(read.run)
    }
}
