//! Scripted workflow run reads for the GitHub stand-in.
//!
//! A watch reads a run in two requests: the run, then the jobs of the
//! attempt the run reported. A scripted read answers both, so the jobs a
//! test sees always belong to the run reply that preceded them.

use std::collections::VecDeque;

use serde_json::{Value, json};

/// One job to report: name, status, and conclusion, in REST vocabulary.
pub type Job<'a> = (&'a str, &'a str, Option<&'a str>);

/// What a run looks like at one moment.
pub struct RunState<'a> {
    /// Commit the run was started for.
    pub head: &'a str,
    /// Attempt the run is on.
    pub attempt: u64,
    /// Lifecycle status, such as `in_progress` or `completed`.
    pub status: &'a str,
    /// Conclusion, once completed.
    pub conclusion: Option<&'a str>,
}

/// The two replies that make up one read of a run.
struct RunRead {
    /// Body of the run reply.
    run: String,
    /// Body of the jobs reply.
    jobs: String,
}

/// Scripted reads of one workflow run; the last one repeats.
#[derive(Default)]
pub(super) struct RunScript {
    /// Reads not yet started.
    reads: VecDeque<RunRead>,
    /// Jobs belonging to the run reply given most recently.
    current_jobs: Option<String>,
}

/// Whether `path` reads a workflow run or its jobs.
pub(super) fn is_run_path(path: &str) -> bool {
    path.starts_with("/repos/") && path.contains("/actions/runs/")
}

impl RunScript {
    /// Queue one read of a run in `state` with the given `jobs`.
    pub(super) fn push(&mut self, state: &RunState<'_>, jobs: &[Job<'_>]) {
        let run = json!({
            "id": 42,
            "name": "CI",
            "run_attempt": state.attempt,
            "status": state.status,
            "conclusion": state.conclusion,
            "head_sha": state.head,
            "html_url": "https://github.com/leynos/example/actions/runs/42"
        });
        let json_jobs: Vec<Value> = jobs
            .iter()
            .map(|(name, status, conclusion)| {
                json!({
                    "name": name,
                    "status": status,
                    "conclusion": conclusion,
                    "html_url": format!("https://ci.example/job/{name}")
                })
            })
            .collect();
        self.reads.push_back(RunRead {
            run: run.to_string(),
            jobs: json!({ "total_count": json_jobs.len(), "jobs": json_jobs }).to_string(),
        });
    }

    /// Answer a request for the run or for its jobs.
    pub(super) fn answer(&mut self, path: &str) -> (u16, String) {
        let body = if path.contains("/jobs") {
            self.current_jobs.clone()
        } else {
            self.next_run()
        };
        body.map_or_else(
            || (500, json!({ "message": "no run scripted" }).to_string()),
            |payload| (200, payload),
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
