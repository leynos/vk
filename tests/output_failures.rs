//! Exercise command output failures through the generated binary.

#![cfg(unix)]

use bytes::Bytes;
use http_body_util::Full;
use hyper::Response;
use rstest::rstest;
use serde_json::json;
use std::error::Error;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use command::vk_cmd;
use utils::start_mitm;
use vk_test_support::{command, utils};

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// Run one successful API read against a selected stdout descriptor.
///
/// For example, an invalid stdout still receives a valid GraphQL response
/// before the binary attempts to render the issue or pull request.
async fn run_with_stdout(command: &'static str, stdout: Stdio) -> TestResult<(Output, usize)> {
    let (address, handler, shutdown) = start_mitm().await?;
    let hits = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&hits);
    let payload = json!({"data": {"repository": {
        "issue": {"title": "Proof title", "body": "Proof body"},
        "pullRequest": {"reviewThreads": {
            "nodes": [], "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}
    }}})
    .to_string();
    *handler
        .lock()
        .map_err(|_| std::io::Error::other("test HTTP handler was poisoned"))? =
        Box::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            Response::new(Full::new(Bytes::from(payload.clone())))
        });

    let result = tokio::task::spawn_blocking(move || {
        let reference = match command {
            "pr" => "https://github.com/o/r/pull/1",
            "issue" => "https://github.com/o/r/issues/1",
            _ => unreachable!("the test table names a supported command"),
        };
        vk_cmd(address)
            .expect("locate vk")
            .arg(command)
            .arg(reference)
            .stdout(stdout)
            .output()
    })
    .await;
    shutdown.shutdown().await;
    let output = result??;
    Ok((output, hits.load(Ordering::SeqCst)))
}

#[rstest]
#[case::pr("pr")]
#[case::issue("issue")]
#[tokio::test]
async fn read_only_stdout_makes_the_command_fail(#[case] command: &'static str) -> TestResult<()> {
    let file = tempfile::NamedTempFile::new()?;
    let readonly = cap_std::fs::File::open_ambient(file.path(), cap_std::ambient_authority())?;
    let (output, hits) = run_with_stdout(command, Stdio::from(readonly.into_std())).await?;
    assert!(
        hits > 0,
        "{command} must reach the response before output fails"
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "{command} must report the I/O failure"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("io error"),
        "{command} gave another failure: {stderr}"
    );
    Ok(())
}

#[rstest]
#[case::pr("pr")]
#[case::issue("issue")]
#[tokio::test]
async fn closed_pipe_ends_the_command_quietly(#[case] command: &'static str) -> TestResult<()> {
    let (reader, writer) = UnixStream::pair()?;
    drop(reader);
    let (output, hits) = run_with_stdout(command, Stdio::from(OwnedFd::from(writer))).await?;
    assert!(
        hits > 0,
        "{command} must reach the response before the pipe closes"
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "{command} treats a closed reader as done"
    );
    assert!(
        output.stderr.is_empty(),
        "{command} reported a closed pipe: {output:?}"
    );
    Ok(())
}
