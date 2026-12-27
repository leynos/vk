//! Map reply failures to stable CLI status codes and redacted diagnostics.

use super::Failure;
use crate::reply::outcome::FailureClass;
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
    /// Invocation trace key, independent of the public tracking identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) run_id: Option<&'a str>,
    /// Suggested delay from GitHub's rate-limit headers, when supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) retry_after_seconds: Option<u64>,
}

impl<'a> From<&'a Failure> for Diagnostic<'a> {
    fn from(error: &'a Failure) -> Self {
        Self {
            schema_version: "1",
            kind: "vk.reply.diagnostic",
            class: error.class.as_str(),
            code: error.code,
            exit_code: exit_code(error.class),
            retryable: error.retryable,
            message: message(error),
            write_state: error.write_state.as_str(),
            tracking_id: error.context.tracking_id.as_deref(),
            reply_url: error.context.reply_url.as_deref(),
            run_id: None,
            retry_after_seconds: error.retry_after_seconds,
        }
    }
}

/// Only this adapter assigns process status values to domain categories.
fn exit_code(class: FailureClass) -> u8 {
    match class {
        FailureClass::Usage => 2,
        FailureClass::Authentication => 3,
        FailureClass::TargetUnavailable => 4,
        FailureClass::OutcomeUnverified => 5,
        FailureClass::RateLimited => 6,
        FailureClass::UpstreamUnavailable => 7,
        FailureClass::Timeout => 8,
        FailureClass::Interrupted => 130,
        FailureClass::Failed => 1,
    }
}

/// Avoid reflecting untrusted input, upstream text or sensitive paths.
fn message(error: &Failure) -> String {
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
        "conflicting_token_sources" => {
            "Set exactly one of [reply].github_token_file or [reply].github_token_files."
        }
        "empty_token_pool" => "[reply].github_token_files must name at least one token file.",
        "duplicate_token_name" => {
            "Each [reply].github_token_files entry must have a unique file name."
        }
        "credential_selection_required" => {
            "Supply --posting-credential NAME to choose a file from [reply].github_token_files."
        }
        "unknown_reply_credential" => {
            "The requested --posting-credential does not name a configured token file."
        }
        "duplicate_token_value" => "Two configured token files contain the same token.",
        "rate_limited" => "GitHub has rate-limited this request.",
        _ => code,
    }
    .to_owned()
}

/// Host file metadata is relevant only when rendering command failures.
pub(super) struct CommandFailure {
    /// Stable failure facts for all command paths.
    pub(super) failure: Failure,
    /// Mode of an unsafe file reported by the checked host reader.
    pub(super) mode: Option<u32>,
}

impl From<Failure> for CommandFailure {
    fn from(failure: Failure) -> Self {
        Self {
            failure,
            mode: None,
        }
    }
}

impl CommandFailure {
    /// Enrich diagnostics with command metadata without modifying the domain.
    pub(super) fn diagnostic<'a>(&'a self, run_id: &'a str) -> Diagnostic<'a> {
        let mut document = Diagnostic::from(&self.failure);
        document.run_id = Some(run_id);
        if let Some(mode) = self.mode {
            document.message = format!("{} (mode {mode:o}). Use chmod 600.", document.code);
        }
        document
    }
}
