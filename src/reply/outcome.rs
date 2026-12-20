//! Reply failures carry recovery facts independent of the output format.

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
    pub(crate) class: &'static str,
    /// Stable failure reason.
    pub(crate) code: &'static str,
    /// Whether a delayed retry may succeed.
    pub(crate) retryable: bool,
    /// Known effect of the attempted write.
    pub(crate) write_state: &'static str,
    /// Correlation identifier when available.
    pub(crate) tracking_id: Option<String>,
    /// Verified or accepted comment URL.
    pub(crate) reply_url: Option<String>,
    /// Suggested wait before retrying.
    pub(crate) retry_after_seconds: Option<u64>,
    /// Whether the posting identity authored the target already read.
    pub(crate) author_is_reply_author: bool,
    /// Outcome of an attempted uncertain-write reconciliation.
    pub(crate) reconciliation: Option<&'static str>,
}

impl Failure {
    /// Create a failure before any known write.
    pub(crate) fn new(class: &'static str, code: &'static str) -> Self {
        Self(Box::new(Details {
            class,
            code,
            retryable: false,
            write_state: "not_posted",
            tracking_id: None,
            reply_url: None,
            retry_after_seconds: None,
            author_is_reply_author: false,
            reconciliation: None,
        }))
    }
    /// Report invalid caller input before any write.
    pub(crate) fn usage(code: &'static str) -> Self {
        Self::new("usage", code)
    }
    /// Report a missing or mismatched target.
    pub(crate) fn target(code: &'static str) -> Self {
        Self::new("target_unavailable", code)
    }
    /// Report an unusable posting identity.
    pub(crate) fn authentication(code: &'static str) -> Self {
        Self::new("authentication", code)
    }
    /// Report an uncertain or unverified write.
    pub(crate) fn unverified(code: &'static str, state: &'static str) -> Self {
        let mut failure = Self::new("outcome_unverified", code);
        failure.0.write_state = state;
        failure
    }

    /// Retain the public identifier even after delivery failure.
    pub(crate) fn set_tracking_id(&mut self, id: String) {
        self.0.tracking_id = Some(id);
    }

    /// Record a verified URL when available.
    pub(crate) fn set_reply_url(&mut self, url: Option<String>) {
        self.0.reply_url = url;
    }

    /// Mark an accepted reply whose output could not be delivered.
    pub(crate) fn mark_posted(&mut self, url: String) {
        self.0.write_state = "posted";
        self.set_reply_url(Some(url));
    }

    /// Only definite refusals can authorize a retry.
    pub(crate) fn mark_retryable(&mut self) {
        self.0.retryable = true;
    }

    /// A delay alone never authorizes replay of an uncertain write.
    pub(crate) fn set_retry_after(&mut self, delay: Option<u64>) {
        self.0.retry_after_seconds = delay;
    }

    /// Retain the observed author match across a later failure.
    pub(crate) fn set_author_match(&mut self, matches: bool) {
        self.0.author_is_reply_author = matches;
    }

    /// Preserve the final recovery observation independently of the HTTP status.
    pub(crate) fn set_reconciliation(&mut self, outcome: Option<&'static str>) {
        self.0.reconciliation = outcome;
    }
}
