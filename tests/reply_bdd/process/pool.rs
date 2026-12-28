//! Human and JSON preview snapshots for each selected pool account.

use std::process::{Output, Stdio};

use super::layout::Streams;
use super::{Run, github};

/// Expected preview documents and snapshots for both synthetic identities.
#[derive(Clone, Copy)]
struct Preview {
    /// Credential selector passed on the command line.
    selector: &'static str,
    /// Fixture login for the selected credential.
    login: &'static str,
    /// Fixture credential label used on every request.
    #[cfg(unix)]
    label: &'static str,
}

const PREVIEWS: [Preview; 2] = [
    Preview {
        selector: github::NAME_A,
        login: github::LOGIN_A,
        #[cfg(unix)]
        label: github::LABEL_A,
    },
    Preview {
        selector: github::NAME_B,
        login: github::LOGIN_B,
        #[cfg(unix)]
        label: github::LABEL_B,
    },
];

/// Captured output streams inspected for leaked private values.
struct Captured<'a> {
    /// Rendered result stream.
    stdout: &'a str,
    /// Trace and diagnostic stream.
    stderr: &'a str,
}

/// Assert that no private value leaked into captured process output.
fn assert_redacted(captured: &Captured<'_>) {
    for private in [
        github::CREDENTIAL_A,
        github::CREDENTIAL_B,
        github::NAME_A,
        github::NAME_B,
        "octocat",
    ] {
        assert!(
            !captured.stdout.contains(private) && !captured.stderr.contains(private),
            "preview exposed {private}"
        );
    }
    for login in [github::LOGIN_A, github::LOGIN_B] {
        assert!(
            !captured.stderr.contains(login),
            "trace exposed login {login}"
        );
    }
    assert!(
        !captured.stderr.contains("Private body."),
        "trace must not echo the message body"
    );
}

/// Check and snapshot the human preview for one selected identity.
#[expect(
    clippy::panic_in_result_fn,
    reason = "Result propagates fixture errors while assertions identify contract failures"
)]
fn assert_human_preview(
    selected: Preview,
    output: Output,
) -> Result<(), Box<dyn std::error::Error>> {
    assert!(output.status.success(), "pool preview should succeed");
    let stdout = String::from_utf8(output.stdout)?;
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stdout.contains(&format!("Posting as: @{}\n", selected.login)),
        "human preview must name the selected account: {stdout}"
    );
    assert!(
        stdout.contains("Private body."),
        "human preview must include the composed body"
    );
    for field in [
        "run_id",
        "identity_preflight",
        "target_read",
        "preview",
        "vk_reply_attempts_total=1",
        "vk_reply_stage_duration_seconds",
    ] {
        assert!(stderr.contains(field), "trace should contain {field}");
    }
    assert_redacted(&Captured {
        stdout: &stdout,
        stderr: &stderr,
    });
    let snapshot = stdout
        .replace(
            &format!("Posting as: @{}", selected.login),
            "Posting as: @LOGIN",
        )
        .replace("Private body.", "MESSAGE_BODY");
    insta::allow_duplicates! {
        insta::assert_snapshot!(snapshot, @r"
        issue_comment https://github.com/acme/widgets/pull/123#issuecomment-4002
        ---
        @mona https://github.com/acme/widgets/pull/123#issuecomment-4002

        MESSAGE_BODY

        <!-- vk-reply:6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a -->
        ---
        Posting as: @LOGIN
        Tracking-ID: 6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a
        ");
    }
    Ok(())
}

/// Check and snapshot the JSON contract for one selected identity.
#[expect(
    clippy::panic_in_result_fn,
    reason = "Result propagates fixture errors while assertions identify contract failures"
)]
fn assert_json_preview(
    selected: Preview,
    output: Output,
) -> Result<(), Box<dyn std::error::Error>> {
    assert!(output.status.success(), "pool preview should succeed");
    let stdout = String::from_utf8(output.stdout)?;
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stderr.is_empty(),
        "JSON mode must install no subscriber or recorder: {stderr}"
    );
    assert_redacted(&Captured {
        stdout: &stdout,
        stderr: &stderr,
    });
    let document: serde_json::Value = serde_json::from_str(&stdout)?;
    assert_eq!(
        document.get("kind"),
        Some(&serde_json::json!("vk.reply.preview")),
        "JSON preview document kind"
    );
    assert_eq!(
        document.get("posting_login"),
        Some(&serde_json::json!(selected.login)),
        "JSON preview must name the selected account"
    );
    let redacted = super::super::result_steps::redacted_login(&document, selected.login);
    let rendered = super::super::result_steps::contract(
        &redacted,
        &[
            "/schema_version",
            "/kind",
            "/posting_login",
            "/tracking/placement",
            "/tracking/response_requested",
            "/requests/rest",
            "/exit_code",
        ],
    );
    insta::allow_duplicates! {
        insta::assert_snapshot!(rendered, @r#"
        /schema_version = "1"
        /kind = "vk.reply.preview"
        /posting_login = "@LOGIN"
        /tracking/placement = "marker"
        /tracking/response_requested = false
        /requests/rest = 2
        /exit_code = 0
        "#);
    }
    Ok(())
}

#[tokio::test]
async fn human_preview_snapshots_both_pool_identities() {
    for selected in PREVIEWS {
        let run = Run::with_layout(
            "human preview",
            &["--dry-run", "--posting-credential", selected.selector],
            Streams::piped(Stdio::piped()),
            true,
        )
        .expect("prepare the test fixture");
        #[cfg(unix)]
        let record = std::sync::Arc::clone(&run.record);
        let output = run.finish().await.expect("prepare the test fixture");
        assert_human_preview(selected, output).expect("prepare the test fixture");
        #[cfg(unix)]
        {
            let log = record
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(
                log.credentials,
                [selected.label, selected.label],
                "every preview request must use the selected credential"
            );
            assert_eq!(
                log.routes,
                ["GET /user", "GET /repos/acme/widgets/issues/comments/4002"],
                "preview reads only identity and target"
            );
        }
    }
}

#[tokio::test]
async fn json_preview_snapshots_both_pool_identities() {
    for selected in PREVIEWS {
        let run = Run::with_layout(
            "json preview",
            &[
                "--json",
                "--dry-run",
                "--posting-credential",
                selected.selector,
            ],
            Streams::piped(Stdio::piped()),
            true,
        )
        .expect("prepare the test fixture");
        #[cfg(unix)]
        let record = std::sync::Arc::clone(&run.record);
        let output = run.finish().await.expect("prepare the test fixture");
        assert_json_preview(selected, output).expect("prepare the test fixture");
        #[cfg(unix)]
        {
            let log = record
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(
                log.credentials,
                [selected.label, selected.label],
                "every preview request must use the selected credential"
            );
            assert_eq!(
                log.routes,
                ["GET /user", "GET /repos/acme/widgets/issues/comments/4002"],
                "preview reads only identity and target"
            );
        }
    }
}
