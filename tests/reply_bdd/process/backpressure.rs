//! Live but unresponsive output peers must not strand the reply process.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use rstest::rstest;
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::time::timeout;

use super::{Run, assert_write_count, github, unavailable_stream};

/// Allow time for process startup, still far shorter than the default timeout.
const WATCHDOG: Duration = Duration::from_secs(5);

#[rstest]
#[case::diagnostic("the lifecycle account", 3)]
#[case::trace("human write", 0)]
#[case::delivery_error("closed stdout", 1)]
#[tokio::test]
async fn full_stderr_cannot_strand_the_command(
    #[case] case: &str,
    #[case] exit: i32,
) -> Result<(), Box<dyn std::error::Error>> {
    let (peer, stderr) = unavailable_stream(true)?;
    let open_peer = peer.ok_or("stderr must stay open")?;
    let stdout = if exit == 1 {
        unavailable_stream(false)?.1
    } else {
        Stdio::piped()
    };
    let mut args = vec!["--timeout", "1s"];
    if exit != 0 {
        args.push("--json");
    }
    let run = Run::with_streams(case, &args, stdout, stderr)?;
    let record = Arc::clone(&run.record);
    let output = timeout(WATCHDOG, run.finish()).await??;
    drop(open_peer);
    assert_eq!(
        output.status.code(),
        Some(exit),
        "stderr must preserve the original exit for {case}"
    );
    assert_write_count(&record, exit != 3);
    if exit == 0 {
        assert!(
            output
                .stdout
                .starts_with(b"https://github.com/acme/widgets/pull/123#issuecomment-6001\n"),
            "the verified URL must survive trace backpressure"
        );
    } else {
        assert!(
            output.stdout.is_empty(),
            "a diagnostic never belongs on stdout"
        );
    }
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Result propagates fixture errors while assertions identify contract failures"
)]
#[tokio::test]
async fn stalled_preview_reader_receives_only_a_json_prefix()
-> Result<(), Box<dyn std::error::Error>> {
    let mut run = Run::with_stdout(
        "large preview",
        &["--json", "--dry-run", "--timeout", "1s"],
        Stdio::piped(),
    )?;
    let record = Arc::clone(&run.record);
    let mut reader = run.child.stdout.take().ok_or("missing stdout pipe")?;
    // Keep the pipe open without draining it until the child has exited.
    let mut prefix = [0; 64];
    timeout(WATCHDOG, reader.read_exact(&mut prefix)).await??;
    assert!(
        prefix.starts_with(b"{"),
        "the peer must accept a nonempty JSON prefix"
    );
    let output = timeout(WATCHDOG, run.finish()).await??;
    let mut partial = prefix.to_vec();
    timeout(WATCHDOG, reader.read_to_end(&mut partial)).await??;
    assert!(
        serde_json::from_slice::<Value>(&partial).is_err_and(|error| error.is_eof()),
        "stdout must be an incomplete document, not a framed success"
    );
    assert_write_count(&record, false);
    assert_eq!(
        output.status.code(),
        Some(1),
        "partial delivery is an output failure"
    );
    let diagnostic: Value = serde_json::from_slice(&output.stderr)?;
    assert_eq!(
        diagnostic.get("code").and_then(Value::as_str),
        Some("output_failed"),
        "stderr identifies the partial write"
    );
    assert_eq!(
        diagnostic.get("write_state").and_then(Value::as_str),
        Some("not_posted"),
        "a preview never creates a reply"
    );
    assert_eq!(
        diagnostic.get("tracking_id").and_then(Value::as_str),
        Some(github::PREVIOUS),
        "retain the tracking ID after stdout delivery fails"
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Result propagates fixture errors while assertions identify contract failures"
)]
#[tokio::test]
async fn blocked_self_warning_cannot_consume_preview_budget()
-> Result<(), Box<dyn std::error::Error>> {
    let (peer, stderr) = unavailable_stream(true)?;
    let blocked_peer = peer.ok_or("the blocked peer must stay alive")?;
    let run = Run::with_streams(
        "same author",
        &["--dry-run", "--timeout", "100ms"],
        Stdio::piped(),
        stderr,
    )?;
    let output = timeout(WATCHDOG, run.finish()).await??;
    drop(blocked_peer);
    assert!(
        output.status.success(),
        "a blocked warning cannot change preview status: {:?}",
        output.status
    );
    assert!(
        String::from_utf8(output.stdout)?.contains("@writer "),
        "the completed preview must reach stdout before the warning"
    );
    Ok(())
}
