//! Observe the real process at the signal, tracing and human output boundaries.

use std::io;
use std::net::TcpListener;
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cap_std::fs::Dir;
#[cfg(unix)]
use rstest::rstest;
use tokio::process::{Child, Command};
use tokio::time::timeout;

use super::github::{self, Record};
use super::sandbox::write;

#[cfg(unix)]
#[path = "process/backpressure.rs"]
mod backpressure;
#[path = "process/observations.rs"]
mod observations;
#[path = "process/pool.rs"]
mod pool;

/// Keep the temporary home alive until the child exits.
struct Run {
    /// Synthetic settings and credential files.
    _home: tempfile::TempDir,
    /// The executable, automatically killed on a failed assertion.
    child: Child,
    /// Requests logged before the loopback handler stalls.
    #[cfg(unix)]
    record: Arc<Mutex<Record>>,
}

impl Run {
    /// Each test owns a single-thread runtime that drops the server at teardown.
    /// Configure stdout before spawning so failure tests have no reader race.
    fn with_stdout(case: &str, args: &[&str], stdout: Stdio) -> io::Result<Self> {
        Self::with_streams(case, args, stdout, Stdio::piped())
    }

    /// Supply live peers before spawning so backpressure exists from startup.
    fn with_streams(case: &str, args: &[&str], stdout: Stdio, stderr: Stdio) -> io::Result<Self> {
        Self::with_layout(case, args, stdout, stderr, false)
    }

    /// Use a two-entry pool and `.env` only for the selected account.
    fn with_pool_stdout(case: &str, args: &[&str], stdout: Stdio) -> io::Result<Self> {
        Self::with_layout(case, args, stdout, Stdio::piped(), true)
    }

    /// Build a private home with either singular or pooled credentials.
    fn with_layout(
        case: &str,
        args: &[&str],
        stdout: Stdio,
        stderr: Stdio,
        pool: bool,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let home = tempfile::tempdir()?;
        let dir = Dir::open_ambient_dir(home.path(), cap_std::ambient_authority())?;
        dir.create_dir("vk")?;
        let config = if pool {
            write(&dir, github::NAME_A, github::CREDENTIAL_A, 0o600)?;
            write(&dir, github::NAME_B, github::CREDENTIAL_B, 0o600)?;
            format!(
                "[reply]\ngithub_token_files=['${{CREDENTIALS_DIRECTORY}}/{}', \
                 '${{CREDENTIALS_DIRECTORY}}/{}']\nlifecycle_login='octocat'\n\
                 api_origin='http://{address}'\n",
                github::NAME_A,
                github::NAME_B
            )
        } else {
            write(&dir, "token", github::CREDENTIAL, 0o600)?;
            format!(
                "[reply]\ngithub_token_file='~/token'\nlifecycle_login='octocat'\napi_origin='http://{address}'\n"
            )
        };
        write(&dir, "vk/config.toml", &config, 0o600)?;
        let record = Arc::new(Mutex::new(Record::default()));
        tokio::spawn(github::serve(
            listener,
            String::new(),
            case.into(),
            Arc::clone(&record),
        ));
        let body = if case == "large preview" {
            // Each of these characters expands to six bytes on the JSON wire.
            "\u{1}".repeat(60_000)
        } else {
            "Private body.".to_owned()
        };
        let mut command = Command::new(env!("CARGO_BIN_EXE_vk"));
        command
            .env_clear()
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path());
        if pool {
            command.env("CREDENTIALS_DIRECTORY", home.path());
        }
        let child = command
            .env(
                "VK_REPLY_TRACE",
                if case == "same author" { "0" } else { "1" },
            )
            .env("RUST_LOG", "trace")
            .args([
                "reply",
                "123#issuecomment-4002",
                "--repo",
                "acme/widgets",
                "-m",
                &body,
                "--tracking-id",
                github::PREVIOUS,
            ])
            .args(args)
            .kill_on_drop(true)
            .stdout(stdout)
            .stderr(stderr)
            .spawn()?;
        Ok(Self {
            _home: home,
            child,
            #[cfg(unix)]
            record,
        })
    }

    /// Wait for a specific observed request, without guessing startup latency.
    #[cfg(unix)]
    async fn interrupt_at(&self, route: &str) -> Result<(), Box<dyn std::error::Error>> {
        use nix::sys::signal::{Signal, kill};
        use nix::unistd::Pid;
        timeout(Duration::from_secs(5), async {
            while !self.saw(route) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        let pid = self.child.id().ok_or("child exited before the signal")?;
        kill(Pid::from_raw(i32::try_from(pid)?), Signal::SIGTERM)?;
        Ok(())
    }

    /// Read a single observation without holding the mutex across a wait.
    #[cfg(unix)]
    fn saw(&self, route: &str) -> bool {
        self.record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .routes
            .iter()
            .any(|seen| seen == route)
    }

    /// Never let a broken cancellation path strand the test process.
    async fn finish(self) -> io::Result<Output> {
        timeout(Duration::from_secs(10), self.child.wait_with_output()).await?
    }
}

#[cfg(unix)]
#[rstest]
#[case::before_dispatch(false)]
#[case::after_dispatch(true)]
#[tokio::test]
async fn interruption_preserves_dispatch(
    #[case] dispatched: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let (case, route, exit, state) = if dispatched {
        (
            "a stalled POST",
            "POST /repos/acme/widgets/issues/123/comments",
            5,
            "unknown",
        )
    } else {
        ("a stalled identity", "GET /user", 130, "not_posted")
    };
    let run = Run::with_stdout(case, &["--json"], Stdio::piped())?;
    run.interrupt_at(route).await?;
    let output = run.finish().await?;
    assert_eq!(
        output.status.code(),
        Some(exit),
        "incorrect exit after SIGTERM"
    );
    assert!(output.stdout.is_empty(), "an interruption cannot succeed");
    let document: serde_json::Value = serde_json::from_slice(&output.stderr)?;
    assert_eq!(
        document
            .get("write_state")
            .and_then(serde_json::Value::as_str),
        Some(state),
        "wrong state at {route}"
    );
    Ok(())
}

#[tokio::test]
async fn human_preview_and_trace() -> Result<(), Box<dyn std::error::Error>> {
    let run = Run::with_stdout("human preview", &["--dry-run"], Stdio::piped())?;
    let output = run.finish().await?;
    assert!(output.status.success(), "preview should succeed");
    let trace = String::from_utf8(output.stderr)?;
    for field in [
        "run_id",
        "identity_preflight",
        "target_read",
        "preview",
        "vk_reply_attempts_total=1",
        "vk_reply_stage_duration_seconds",
    ] {
        assert!(trace.contains(field), "trace should contain {field}");
    }
    for private in [
        github::PREVIOUS,
        github::CREDENTIAL,
        "Private body.",
        "mona",
        "octocat",
        "writer",
    ] {
        assert!(!trace.contains(private), "trace exposed a private field");
    }
    let stdout = String::from_utf8(output.stdout)?;
    assert!(
        stdout.contains("Posting as: @writer"),
        "preview must name the verified posting login"
    );
    let snapshot = stdout.replace("Posting as: @writer", "Posting as: @LOGIN");
    insta::assert_snapshot!(snapshot, @r"
    issue_comment https://github.com/acme/widgets/pull/123#issuecomment-4002
    ---
    @mona https://github.com/acme/widgets/pull/123#issuecomment-4002

    Private body.

    <!-- vk-reply:6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a -->
    ---
    Posting as: @LOGIN
    Tracking-ID: 6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a
    ");
    Ok(())
}

#[tokio::test]
async fn human_verified_reply() -> Result<(), Box<dyn std::error::Error>> {
    let run = Run::with_stdout("human write", &[], Stdio::piped())?;
    let output = run.finish().await?;
    assert!(output.status.success(), "verified write should succeed");
    insta::assert_snapshot!(String::from_utf8(output.stdout)?, @r"
    https://github.com/acme/widgets/pull/123#issuecomment-6001
    Tracking-ID: 6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a
    ");
    Ok(())
}

#[cfg(unix)]
#[rstest]
#[case::posted(false, false)]
#[case::preview(true, false)]
#[case::blocked(false, true)]
#[tokio::test]
async fn unavailable_stdout_preserves_recovery_fields(
    #[case] preview: bool,
    #[case] blocked: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use serde_json::Value;
    let (mut args, state, url) = if preview {
        (vec!["--json", "--dry-run"], "not_posted", None)
    } else {
        (
            vec!["--json"],
            "posted",
            Some("https://github.com/acme/widgets/pull/123#issuecomment-6001"),
        )
    };
    args.extend(["--timeout", "1s"]);
    let (_reader, writer) = unavailable_stream(blocked)?;
    let run = Run::with_stdout("unavailable stdout", &args, writer)?;
    let record = Arc::clone(&run.record);
    let output = run.finish().await?;
    assert_write_count(&record, !preview);
    assert_eq!(
        output.status.code(),
        Some(1),
        "broken stdout is a delivery failure"
    );
    let error: Value = serde_json::from_slice(&output.stderr)?;
    assert_eq!(
        error.get("code").and_then(Value::as_str),
        Some("output_failed"),
        "diagnose the failed stream"
    );
    assert_eq!(
        error.get("write_state").and_then(Value::as_str),
        Some(state),
        "retain the remote outcome"
    );
    assert_eq!(
        error.get("tracking_id").and_then(Value::as_str),
        Some(github::PREVIOUS),
        "retain the correlation ID"
    );
    assert_eq!(
        error.get("reply_url").and_then(Value::as_str),
        url,
        "only a verified result carries a URL"
    );
    assert_eq!(
        error.get("retryable").and_then(Value::as_bool),
        Some(false),
        "never invite blind retries"
    );
    Ok(())
}

/// Verify the remote effects independently of the output diagnostic.
#[cfg(unix)]
fn assert_write_count(record: &Mutex<Record>, posted: bool) {
    let log = record
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let writes = log
        .routes
        .iter()
        .filter(|route| route.starts_with("POST "))
        .count();
    assert_eq!(
        writes,
        usize::from(posted),
        "rendering must never cause a retry"
    );
    let verified = log
        .routes
        .iter()
        .any(|route| route == "GET /repos/acme/widgets/issues/comments/6001");
    assert_eq!(
        verified, posted,
        "a real write must reach read-back before output fails"
    );
}

/// A full, still-open stream forces a blocking write. Keep its peer alive
/// through process exit, otherwise the test would only exercise a broken pipe.
#[cfg(unix)]
fn unavailable_stream(
    blocked: bool,
) -> io::Result<(Option<std::os::unix::net::UnixStream>, Stdio)> {
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    let (reader, mut writer) = UnixStream::pair()?;
    if blocked {
        writer.set_nonblocking(true)?;
        loop {
            match writer.write(&[0; 4096]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        writer.set_nonblocking(false)?;
    }
    Ok((
        blocked.then_some(reader),
        Stdio::from(OwnedFd::from(writer)),
    ))
}
