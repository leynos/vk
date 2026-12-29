//! Quota, branch-policy, and event-stream scripting for watch tests.

use crate::stub_github::{PolicyScript, StubGitHub, events, lock, quota};

/// One thing a scripted stream does after a given number of checks reads.
#[derive(Debug, Clone, Copy)]
pub enum StreamStep {
    /// Send an event.
    EventAfterReads(usize),
    /// Hang up.
    CloseAfterReads(usize),
}

impl events::EventScript {
    /// Enrol the account and script the first stream attached.
    pub fn enable(&mut self, steps: Vec<events::ScheduledStep>) {
        self.is_enabled = true;
        self.steps = steps.into_iter().collect();
    }

    /// Enrol the account, but answer the stream request with plain JSON.
    pub fn enable_without_streams(&mut self) {
        self.is_enabled = true;
        self.is_stream_json = true;
    }
}

impl quota::Quota {
    /// Leave GraphQL requests unanswered from now on.
    pub const fn hold_graphql(&mut self) {
        self.is_holding = true;
    }

    /// GraphQL requests received and not yet answered.
    pub const fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Refuse the next GraphQL request, asking for a wait of `seconds`.
    pub const fn limit_next_graphql(&mut self, seconds: u32) {
        self.retry_after = Some(seconds);
    }
}

impl PolicyScript {
    /// Require `context` through a ruleset.
    pub fn require_by_ruleset(&mut self, context: &str) {
        self.ruleset.push(context.to_owned());
    }

    /// Require `context` through classic branch protection.
    pub fn require_by_protection(&mut self, context: &str) {
        self.protection.push(context.to_owned());
    }

    /// Install the App without the Administration permission.
    pub const fn withhold_administration(&mut self) {
        self.is_administration_withheld = true;
    }

    /// Hide classic protection behind a `404`, whatever the token holds.
    pub const fn refuse_protection(&mut self) {
        self.is_protection_refused = true;
    }
}

impl StubGitHub {
    /// Refuse the next GraphQL request, asking for a wait of `seconds`.
    pub fn limit_next_graphql(&self, seconds: u32) {
        lock(&self.state).quota.limit_next_graphql(seconds);
    }

    /// Leave GraphQL requests unanswered until the stub stops.
    pub fn hold_graphql(&self) {
        lock(&self.state).quota.hold_graphql();
    }

    /// GraphQL requests received and not yet answered.
    #[must_use]
    pub fn graphql_in_flight(&self) -> usize {
        lock(&self.state).quota.in_flight()
    }

    /// Enrol the account in Event Streams and script the first stream.
    pub fn stream_events(&self, steps: &[StreamStep]) {
        let steps = steps
            .iter()
            .map(|step| match step {
                StreamStep::EventAfterReads(after_reads) => events::ScheduledStep {
                    after_reads: *after_reads,
                    should_close: false,
                },
                StreamStep::CloseAfterReads(after_reads) => events::ScheduledStep {
                    after_reads: *after_reads,
                    should_close: true,
                },
            })
            .collect();
        lock(&self.state).events.enable(steps);
    }

    /// Enrol the account, but answer the stream request with plain JSON.
    pub fn answer_streams_with_json(&self) {
        lock(&self.state).events.enable_without_streams();
    }
}
