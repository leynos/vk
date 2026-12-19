//! Stable reply failures and machine diagnostic framing.

use serde::Serialize;

/// Small owned diagnostic that carries no raw upstream error or credential.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub(crate) struct Failure(Box<Diagnostic>);

impl std::ops::Deref for Failure {
    type Target = Diagnostic;
    /// Expose diagnostic fields to the composition root.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Failure {
    /// Permit safe enrichment with a tracking identifier or reply URL.
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Serializable machine diagnostic fields.
#[derive(Debug, Serialize)]
pub(crate) struct Diagnostic {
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
    pub(crate) tracking_id: Option<String>,
    /// Known public URL when a write landed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reply_url: Option<String>,
    /// Suggested delay from GitHub's rate-limit headers, when supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) retry_after_seconds: Option<u64>,
}

impl Failure {
    /// Build a safe diagnostic with a stable class and exit code.
    pub(crate) fn new(class: &'static str, code: &'static str, exit_code: u8) -> Self {
        Self(Box::new(Diagnostic {
            schema_version: "1",
            kind: "vk.reply.diagnostic",
            class,
            code,
            exit_code,
            retryable: false,
            message: match code {
                "invalid_body" => "Supply non-empty UTF-8 text of at most 60,000 bytes without NUL or tracking markers.",
                "write_outcome_unknown" => "Check the discussion before retrying. Reuse this tracking ID and body.",
                "duplicate_check_incomplete" => "Could not check every comment. No reply was sent.",
                "tracking_id_conflict" => "This tracking ID already occurs with a different message or placement.",
                "rate_limited" => "GitHub has rate-limited this request.",
                _ => code,
            }.to_owned(),
            write_state: "not_posted",
            tracking_id: None,
            reply_url: None,
            retry_after_seconds: None,
        }))
    }
    /// Report invalid caller input before any write.
    pub(crate) fn usage(code: &'static str) -> Self {
        Self::new("usage", code, 2)
    }
    /// Report a missing or mismatched target.
    pub(crate) fn target(code: &'static str) -> Self {
        Self::new("target_unavailable", code, 4)
    }
    /// Report an unusable posting identity.
    pub(crate) fn authentication(code: &'static str) -> Self {
        Self::new("authentication", code, 3)
    }
    /// Report an uncertain or unverified write.
    pub(crate) fn unverified(code: &'static str, state: &'static str) -> Self {
        let mut failure = Self::new("outcome_unverified", code, 5);
        failure.write_state = state;
        failure
    }
}
