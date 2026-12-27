//! Correlate safe human diagnostics while keeping machine streams isolated.

use super::{Run, Stdio, github};
use rstest::rstest;

#[rstest]
#[case::plain(false)]
#[case::machine(true)]
#[tokio::test]
async fn same_author_without_tracing(#[case] json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut args = vec!["--dry-run"];
    if json {
        args.push("--json");
    }
    let output = Run::with_stdout("same author", &args, Stdio::piped())?
        .finish()
        .await?;
    assert!(output.status.success(), "self-replies are allowed");
    if json {
        let result: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(
            result
                .pointer("/target/author_is_reply_author")
                .and_then(serde_json::Value::as_bool),
            Some(true),
            "expose the coincidence on the target"
        );
        assert!(
            output.stderr.is_empty(),
            "JSON success must have no warnings"
        );
    } else {
        assert_eq!(
            String::from_utf8(output.stderr)?,
            "Warning: the posting account also wrote the target comment. Check the reference.\n",
            "the warning must contain no identity or credential"
        );
    }
    Ok(())
}

#[tokio::test]
async fn uncertain_write_has_correlated_stages() {
    let output = Run::with_stdout("a disconnect without storage", &[], Stdio::piped())
        .expect("prepare the test fixture")
        .finish()
        .await
        .expect("prepare the test fixture");
    assert_eq!(
        output.status.code(),
        Some(5),
        "the write remains unverified"
    );
    let stderr = String::from_utf8(output.stderr).expect("reply diagnostic stderr is UTF-8");
    let id = stderr
        .lines()
        .find_map(|line| line.strip_prefix("Run-ID: "))
        .expect("missing trace handle");
    assert_eq!(id.len(), 16, "trace handles have fixed length");
    let trace = stderr
        .lines()
        .filter(|line| line.contains(" INFO "))
        .collect::<Vec<_>>()
        .join("\n");
    for field in [
        id,
        "dispatching reply",
        "reconciliation",
        "missing",
        "unverified_unknown",
        "vk_reply_attempts_total=1",
    ] {
        assert!(trace.contains(field), "missing event or field {field}");
    }
    for private in [github::CREDENTIAL, github::PREVIOUS, "Private body."] {
        assert!(!trace.contains(private), "trace leaked sensitive text");
    }
}
