//! Map reply failures to stable CLI status codes and redacted diagnostics.

use super::Failure;
use serde::Serialize;

/// Serializable machine diagnostic fields.
#[derive(Debug, Serialize)]
pub(crate) struct Diagnostic<'a> {
    /// Machine output schema revision.
    pub(crate) schema_version: &'static str,
    /// Comment or document type.
    pub(crate) kind: &'static str,
    /// Stable diagnostic category.
    pub(crate) class: &'static str,
    /// Stable diagnostic reason.
    pub(crate) code: &'static str,
    /// Process status code.
    pub(crate) exit_code: u8,
    /// Whether retry after the advised delay may succeed.
    pub(crate) retryable: bool,
    /// Safe diagnostic or preview message.
    pub(crate) message: String,
    /// Known effect of the attempted POST.
    pub(crate) write_state: &'static str,
    /// Correlation identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tracking_id: Option<&'a str>,
    /// Known public URL when a write landed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reply_url: Option<&'a str>,
    /// Suggested delay from GitHub's rate-limit headers, when supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) retry_after_seconds: Option<u64>,
}

impl<'a> From<&'a Failure> for Diagnostic<'a> {
    fn from(error: &'a Failure) -> Self {
        Self {
            schema_version: "1",
            kind: "vk.reply.diagnostic",
            class: error.class,
            code: error.code,
            exit_code: exit_code(error.class),
            retryable: error.retryable,
            message: message(error),
            write_state: error.write_state,
            tracking_id: error.tracking_id.as_deref(),
            reply_url: error.reply_url.as_deref(),
            retry_after_seconds: error.retry_after_seconds,
        }
    }
}

/// Only this adapter assigns process status values to domain categories.
fn exit_code(class: &str) -> u8 {
    match class {
        "usage" => 2,
        "authentication" => 3,
        "target_unavailable" => 4,
        "outcome_unverified" => 5,
        "rate_limited" => 6,
        "upstream_unavailable" => 7,
        "timeout" => 8,
        "interrupted" => 130,
        _ => 1,
    }
}

/// Avoid reflecting untrusted input, upstream text or sensitive paths.
fn message(error: &Failure) -> String {
    if let Some(mode) = error.mode {
        return format!("{} (mode {mode:o}). Use chmod 600.", error.code);
    }
    let code = error.code;
    match code {
        "invalid_arguments" => concat!(
            "Expected a comment URL or [N]#discussion_rID or [N]#issuecomment-ID ",
            "and exactly one of --message or --body-file. See vk reply --help."
        ),
        "invalid_reference" | "repository_unavailable" => concat!(
            "Use a GitHub comment URL, [N]#discussion_rID or [N]#issuecomment-ID. ",
            "For short references supply --repo OWNER/REPO or a Git checkout."
        ),
        "output_failed" => "Could not write the reply result to stdout.",
        "invalid_body" => {
            "Supply non-empty UTF-8 text of at most 60,000 bytes without NUL or tracking markers."
        }
        "write_outcome_unknown" => {
            "Check the discussion before retrying. Reuse this tracking ID and body."
        }
        "duplicate_check_incomplete" => "Could not check every comment. No reply was sent.",
        "tracking_id_conflict" => {
            "This tracking ID already occurs with a different message or placement."
        }
        "rate_limited" => "GitHub has rate-limited this request.",
        _ => code,
    }
    .to_owned()
}
