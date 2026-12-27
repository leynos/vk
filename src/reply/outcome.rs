//! Reply failures carry recovery facts independent of the output format.

/// Semantic failure category used for recovery and exit policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureClass {
    /// Diagnostic label `usage`.
    Usage,
    /// Diagnostic label `authentication`.
    Authentication,
    /// Diagnostic label `target_unavailable`.
    TargetUnavailable,
    /// Diagnostic label `outcome_unverified`.
    OutcomeUnverified,
    /// Diagnostic label `rate_limited`.
    RateLimited,
    /// Diagnostic label `upstream_unavailable`.
    UpstreamUnavailable,
    /// Diagnostic label `timeout`.
    Timeout,
    /// Diagnostic label `interrupted`.
    Interrupted,
    /// Diagnostic label `failed`.
    Failed,
}
impl FailureClass {
    /// Stable label for diagnostics and telemetry.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Authentication => "authentication",
            Self::TargetUnavailable => "target_unavailable",
            Self::OutcomeUnverified => "outcome_unverified",
            Self::RateLimited => "rate_limited",
            Self::UpstreamUnavailable => "upstream_unavailable",
            Self::Timeout => "timeout",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
        }
    }
}
/// Known remote effect of the sole authorized write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteState {
    /// Diagnostic label `not_posted`.
    NotPosted,
    /// Diagnostic label `posted`.
    Posted,
    /// Diagnostic label `unknown`.
    Unknown,
}
impl WriteState {
    /// Stable label for diagnostics and telemetry.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::NotPosted => "not_posted",
            Self::Posted => "posted",
            Self::Unknown => "unknown",
        }
    }
}
/// Result of the bounded recovery search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reconciliation {
    /// Diagnostic label `matched`.
    Matched,
    /// Diagnostic label `missing`.
    Missing,
    /// Diagnostic label `failed`.
    Failed,
}
impl Reconciliation {
    /// Stable label for diagnostics and telemetry.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::Missing => "missing",
            Self::Failed => "failed",
        }
    }
}

/// Invocation facts attached once at the command boundary.
#[derive(Debug, Default)]
pub(crate) struct RecoveryContext {
    /// Caller-visible correlation identifier.
    pub(crate) tracking_id: Option<String>,
    /// True only after a verified target matches the posting identity.
    pub(crate) author_is_reply_author: bool,
}
/// Small owned diagnostic that carries no raw upstream error or credential.
#[derive(Debug)]
pub(crate) struct Failure(Box<Details>);

impl std::ops::Deref for Failure {
    type Target = Details;
    /// Expose diagnostic fields to the composition root.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Recovery facts shared by the service and the command boundary.
#[derive(Debug)]
pub(crate) struct Details {
    /// Semantic category used by recovery policy.
    pub(crate) class: FailureClass,
    /// Stable failure reason.
    pub(crate) code: &'static str,
    /// Whether a delayed retry may succeed.
    pub(crate) retryable: bool,
    /// Known effect of the attempted write.
    pub(crate) write_state: WriteState,
    /// Recovery information for the command boundary.
    pub(crate) context: RecoveryContext,
    /// Verified or accepted comment URL.
    pub(crate) reply_url: Option<String>,
    /// Suggested wait before retrying.
    pub(crate) retry_after_seconds: Option<u64>,

    /// Outcome of an attempted uncertain-write reconciliation.
    pub(crate) reconciliation: Option<Reconciliation>,
}

impl Failure {
    /// Create a failure before any known write.
    pub(crate) fn new(class: FailureClass, code: &'static str) -> Self {
        Self(Box::new(Details {
            class,
            code,
            retryable: false,
            write_state: WriteState::NotPosted,
            context: RecoveryContext::default(),
            reply_url: None,
            retry_after_seconds: None,

            reconciliation: None,
        }))
    }
    /// Report invalid caller input before any write.
    pub(crate) fn usage(code: &'static str) -> Self {
        Self::new(FailureClass::Usage, code)
    }
    /// Report a missing or mismatched target.
    pub(crate) fn target(code: &'static str) -> Self {
        Self::new(FailureClass::TargetUnavailable, code)
    }
    /// Report an unusable posting identity.
    pub(crate) fn authentication(code: &'static str) -> Self {
        Self::new(FailureClass::Authentication, code)
    }
    /// Report an uncertain or unverified write.
    pub(crate) fn unverified(code: &'static str, state: WriteState) -> Self {
        let mut failure = Self::new(FailureClass::OutcomeUnverified, code);
        failure.0.write_state = state;
        failure
    }

    /// Attach invocation facts without mutating a failure held elsewhere.
    pub(crate) fn with_context(mut self, context: RecoveryContext) -> Self {
        self.0.context = context;
        self
    }

    /// Preserve a known URL when verification fails after acceptance.
    pub(crate) fn with_url(mut self, url: Option<String>) -> Self {
        self.0.reply_url = url;
        self
    }

    /// Mark an accepted reply whose output could not be delivered.
    pub(crate) fn mark_posted(&mut self, url: String) {
        self.0.write_state = WriteState::Posted;
        self.0.reply_url = Some(url);
    }

    /// Only definite refusals can authorize a retry.
    pub(crate) fn mark_retryable(&mut self) {
        self.0.retryable = true;
    }

    /// A delay alone never authorizes replay of an uncertain write.
    pub(crate) fn set_retry_after(&mut self, delay: Option<u64>) {
        self.0.retry_after_seconds = delay;
    }

    /// Preserve the final recovery observation independently of the HTTP status.
    pub(crate) fn set_reconciliation(&mut self, outcome: Option<Reconciliation>) {
        self.0.reconciliation = outcome;
    }
}
