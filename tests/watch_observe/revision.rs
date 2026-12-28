//! Process-level tests for how `vk watch` treats a pull request head that
//! moves: the default pin, `--expect-head`, and `--follow-head`.

use rstest::{fixture, rstest};
use serde_json::json;

use super::stub_github::{STUB_BASE, StubGitHub};
use super::watch_support::{WatchSandbox, field};
use super::{HEAD, Harness, OTHER as PUSHED};

/// A stub whose pull request is pushed to while its first check runs, and
/// whose new head then passes.
#[fixture]
fn pushed_while_running() -> std::io::Result<Harness> {
    let sandbox = WatchSandbox::new()?;
    let github = StubGitHub::start()?;
    github.configure(&sandbox)?;
    github.enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    github.enqueue_checks(PUSHED, &[("build", "COMPLETED", Some("SUCCESS"))]);
    Ok(Harness { sandbox, github })
}

#[rstest]
fn a_push_ends_a_pinned_watch(
    #[from(pushed_while_running)] pushed_while_running_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let pushed_while_running = pushed_while_running_result?;
    let run = pushed_while_running.watch(&["--json", "--timeout", "30s"])?;

    anyhow::ensure!(run.code == 4, "a moved head is superseded: {run:?}");
    anyhow::ensure!(
        run.stdout.is_empty(),
        "a pass on a later head is not reported"
    );
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "head_superseded",
        "unexpected diagnostic: {document}"
    );
    Ok(())
}

#[rstest]
fn a_push_is_followed_on_request(
    #[from(pushed_while_running)] pushed_while_running_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let pushed_while_running = pushed_while_running_result?;
    let run = pushed_while_running.watch(&["--json", "--follow-head", "--timeout", "30s"])?;

    anyhow::ensure!(run.code == 0, "the new head passed: {run:?}");
    anyhow::ensure!(
        run.stderr.is_empty(),
        "a completed observation writes no diagnostic"
    );
    let document = run.stdout_document();
    anyhow::ensure!(
        document.pointer("/target/head_sha") == Some(&json!(PUSHED)),
        "the verdict names the head it is for: {document}"
    );
    anyhow::ensure!(
        document.pointer("/target/base_sha") == Some(&json!(STUB_BASE)),
        "the result records what the head would merge into: {document}"
    );
    anyhow::ensure!(
        pushed_while_running.github.graphql_requests() == 3,
        "one read of the old head, then a proposing and a confirming read of the new one"
    );
    Ok(())
}

#[rstest]
fn a_followed_push_is_announced_in_the_transcript(
    #[from(pushed_while_running)] pushed_while_running_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let pushed_while_running = pushed_while_running_result?;
    let run = pushed_while_running.watch(&["--follow-head", "--timeout", "30s"])?;

    anyhow::ensure!(run.code == 0, "the new head passed: {run:?}");
    anyhow::ensure!(
        run.stdout
            .contains("Head moved from 111111111111 to 222222222222; starting again"),
        "a reader is told why the earlier progress no longer applies: {}",
        run.stdout
    );
    Ok(())
}

#[rstest]
fn following_and_expecting_a_head_conflict(
    #[from(pushed_while_running)] pushed_while_running_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let pushed_while_running = pushed_while_running_result?;
    let run = pushed_while_running.watch(&["--json", "--follow-head", "--expect-head", HEAD])?;

    anyhow::ensure!(
        run.code == 2,
        "contradictory policies are a usage error: {run:?}"
    );
    anyhow::ensure!(run.stdout.is_empty(), "a usage error is never a verdict");
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "argument_conflict",
        "unexpected diagnostic: {document}"
    );
    anyhow::ensure!(
        pushed_while_running.github.requests().is_empty(),
        "a usage error is reported before any request"
    );
    Ok(())
}
