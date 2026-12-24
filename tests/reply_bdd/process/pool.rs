//! Human preview output for the selected pool account.

use std::process::Stdio;

use super::layout::Streams;
use super::{Run, github};

#[tokio::test]
async fn human_preview_reports_the_selected_pool_identity() -> Result<(), Box<dyn std::error::Error>>
{
    let run = Run::with_layout(
        "human preview",
        &["--dry-run", "--posting-credential", github::NAME_B],
        Streams::piped(Stdio::piped()),
        true,
    )?;
    #[cfg(unix)]
    let record = std::sync::Arc::clone(&run.record);
    let output = run.finish().await?;
    assert!(output.status.success(), "pool preview should succeed");
    let stdout = String::from_utf8(output.stdout)?;
    assert!(
        stdout.contains("Posting as: @writer-b\n"),
        "human preview must name the selected account: {stdout}"
    );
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
        github::CREDENTIAL_A,
        github::CREDENTIAL_B,
        github::LOGIN_A,
        github::LOGIN_B,
        github::NAME_A,
        github::NAME_B,
        "octocat",
        "Private body.",
    ] {
        assert!(!trace.contains(private), "trace exposed {private}");
    }
    #[cfg(unix)]
    {
        let log = record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            log.credentials,
            [github::LABEL_B, github::LABEL_B],
            "every preview request must use the selected credential"
        );
        assert!(
            log.routes.iter().all(|route| route.starts_with("GET ")),
            "preview must not post"
        );
    }
    Ok(())
}
