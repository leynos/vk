//! Session tests for cancellation, undeliverable output, and token reuse.

use std::future::{pending, ready};
use std::io::{self, Write};

use super::{Wiring, one_check, plan, run, run_with};
use crate::github_app::auth::fake::FakeProvider;
use crate::github_app::budget::fake::OpenBudget;
use crate::github_app::http::fake::FakeHttp;
use crate::watch::plan::OutputMode;

#[tokio::test]
async fn cancellation_before_authentication_requests_no_token() {
    let http = FakeHttp::default();
    let provider = FakeProvider::issuing("ghs_a");
    let plan = plan(|_| {});
    let mut stdout = Vec::new();

    let budget = OpenBudget::default();
    let wiring = Wiring {
        provider: &provider,
        budget: &budget,
        mode: OutputMode::Json,
        cancel: ready(()),
    };
    let result = run_with(&http, &plan, wiring, &mut stdout).await;

    let diagnostic = result.expect_err("the session is cancelled");
    assert_eq!(diagnostic.class.exit_code(), 130, "interrupted exit code");
    assert_eq!(
        provider.calls.get(),
        0,
        "no token is minted for a cancelled watch"
    );
}

/// A stream that refuses every write, like a closed pipe.
struct ClosedPipe;

impl Write for ClosedPipe {
    fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_verdict_that_cannot_be_written_is_not_a_success() {
    let http = FakeHttp::default();
    http.reply(200, &one_check("COMPLETED", Some("SUCCESS")))
        .reply(200, &one_check("COMPLETED", Some("SUCCESS")));
    let provider = FakeProvider::issuing("ghs_a");
    let plan = plan(|_| {});

    let budget = OpenBudget::default();
    let wiring = Wiring {
        provider: &provider,
        budget: &budget,
        mode: OutputMode::Json,
        cancel: pending(),
    };
    let result = run_with(&http, &plan, wiring, &mut ClosedPipe).await;

    let diagnostic = result.expect_err("the result cannot be delivered");
    assert_eq!(
        (diagnostic.class.exit_code(), diagnostic.code),
        (5, "result_not_delivered"),
        "a satisfied verdict nobody could read must not exit with 0"
    );
}

#[tokio::test]
async fn the_token_is_minted_once_for_a_short_observation() {
    let http = FakeHttp::default();
    http.reply(200, &one_check("COMPLETED", Some("SUCCESS")))
        .reply(200, &one_check("COMPLETED", Some("SUCCESS")));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan(|_| {}),
        OutputMode::Json,
    )
    .await;

    assert_eq!(ran.result, Ok(0), "satisfied");
    assert_eq!(
        ran.token_requests, 1,
        "one token serves the whole observation"
    );
    assert!(
        http.sent()
            .iter()
            .all(|request| request.authorization == "Bearer ghs_a"),
        "every read uses the installation token"
    );
}
