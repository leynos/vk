//! Check and run response scripting for watch process tests.

use crate::stub_github::{StubGitHub, checks, lock};

impl StubGitHub {
    /// Queue one complete page of checks for a pull request at `head`.
    pub fn enqueue_checks(&self, head: &str, checks: &[checks::Check<'_>]) {
        self.enqueue_page(head, checks, None);
    }

    /// Queue one page of checks, with a cursor when more pages follow. A
    /// check is marked required when the policy scripted so far requires it,
    /// so script the policy first.
    pub fn enqueue_page(
        &self,
        head: &str,
        checks: &[checks::Check<'_>],
        next_cursor: Option<&str>,
    ) {
        let mut state = lock(&self.state);
        let body = checks::page(head, checks, next_cursor, &|name| {
            state.policy.requires(name)
        });
        state.pages.push(body, next_cursor);
    }
}
