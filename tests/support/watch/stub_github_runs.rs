//! Workflow-run response scripting for watch process tests.

use crate::stub_github::{
    StubGitHub, lock,
    runs::{RunRead, RunScript},
};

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

impl RunScript {
    /// Queue one read of a run in `state` with the given `jobs`.
    pub fn push(&mut self, state: &RunState<'_>, jobs: &[Job<'_>]) {
        let run = serde_json::json!({
            "id": 42,
            "name": "CI",
            "run_attempt": state.attempt,
            "status": state.status,
            "conclusion": state.conclusion,
            "head_sha": state.head,
            "html_url": "https://github.com/leynos/example/actions/runs/42"
        });
        let jobs: Vec<serde_json::Value> = jobs
            .iter()
            .map(|(name, status, conclusion)| {
                serde_json::json!({
                    "name": name,
                    "status": status,
                    "conclusion": conclusion,
                    "html_url": format!("https://ci.example/job/{name}")
                })
            })
            .collect();
        self.reads.push_back(RunRead {
            run: run.to_string(),
            jobs: serde_json::json!({ "total_count": jobs.len(), "jobs": jobs }).to_string(),
        });
    }
}

impl StubGitHub {
    /// Queue one read of the workflow run in `state` with the given `jobs`.
    pub fn enqueue_run(&self, state: &RunState<'_>, jobs: &[Job<'_>]) {
        lock(&self.state).runs.push(state, jobs);
    }
}
