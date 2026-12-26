//! Operational diagnostics and their exit classes.
//!
//! Every way `watch` can end without a completed observation is a
//! [`Diagnostic`]: a stable class that fixes the exit code, a stable
//! machine-readable code, and a message. Machine messages never carry
//! credentials or arbitrary external payloads; detail that is safe only for a
//! human reader travels separately.

use serde::Serialize;

use super::snapshot::Counts;

/// Schema version of the watch documents.
pub(crate) const SCHEMA_VERSION: &str = "1";

/// Exit class of an operational failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagnosticClass {
    /// Invalid target, options, or configuration.
    Usage,
    /// Credentials or required resource access unavailable.
    Authentication,
    /// The pinned head changed.
    Superseded,
    /// Unsupported capability, incomplete policy, or unclassifiable evidence.
    ObservationUnavailable,
    /// The overall deadline expired.
    Timeout,
    /// The caller cancelled observation.
    Interrupted,
}

impl DiagnosticClass {
    /// Process exit code documented for this class.
    pub(crate) const fn exit_code(self) -> u8 {
        match self {
            Self::Usage => 2,
            Self::Authentication => 3,
            Self::Superseded => 4,
            Self::ObservationUnavailable => 5,
            Self::Timeout => 8,
            Self::Interrupted => 130,
        }
    }

    /// Stable class name used in documents and command context.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Authentication => "authentication",
            Self::Superseded => "superseded",
            Self::ObservationUnavailable => "observation_unavailable",
            Self::Timeout => "timeout",
            Self::Interrupted => "interrupted",
        }
    }
}

/// The last state seen before a deadline expired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct LastObservation {
    /// What was preventing a verdict.
    pub(crate) blocking: &'static str,
    /// Head commit of the last snapshot, if one was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) head_sha: Option<String>,
    /// When the last snapshot was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) observed_at: Option<String>,
    /// Tally of the last snapshot's checks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) counts: Option<Counts>,
}

/// One operational failure, ready for either renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Diagnostic {
    /// Exit class.
    pub(crate) class: DiagnosticClass,
    /// Stable machine-readable code within the class.
    pub(crate) code: &'static str,
    /// Message safe for machine output.
    pub(crate) message: String,
    /// Whether repeating the same invocation later may succeed.
    pub(crate) retryable: bool,
    /// Accepted values, when a closed-set value was rejected.
    pub(crate) accepted: Vec<String>,
    /// Extra detail shown only to a human reader.
    pub(crate) human_detail: Option<String>,
    /// Earliest retry time in UTC, when a quota window is known.
    pub(crate) retry_after: Option<Box<str>>,
    /// Last state seen before a timeout.
    pub(crate) last_observation: Option<Box<LastObservation>>,
}

impl Diagnostic {
    /// Build a usage diagnostic with the given code and message.
    pub(crate) fn usage(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(DiagnosticClass::Usage, code, message)
    }

    /// Build a non-retryable diagnostic of `class`.
    pub(crate) fn new(
        class: DiagnosticClass,
        code: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            class,
            code,
            message: message.into(),
            retryable: false,
            retry_after: None,
            accepted: Vec::new(),
            human_detail: None,
            last_observation: None,
        }
    }

    /// Attach the accepted values of a rejected closed-set input.
    #[must_use]
    pub(crate) fn with_accepted(mut self, accepted: Vec<String>) -> Self {
        self.accepted = accepted;
        self
    }

    /// Attach detail that only the human renderer shows.
    #[must_use]
    pub(crate) fn with_human_detail(mut self, detail: impl Into<String>) -> Self {
        self.human_detail = Some(detail.into());
        self
    }

    /// Borrow the machine document for this diagnostic.
    pub(crate) fn document(&self) -> DiagnosticDocument<'_> {
        DiagnosticDocument {
            schema_version: SCHEMA_VERSION,
            kind: "vk.watch.diagnostic",
            class: self.class.as_str(),
            code: self.code,
            exit_code: self.class.exit_code(),
            retryable: self.retryable,
            retry_after: self.retry_after.as_deref(),
            message: &self.message,
            accepted: &self.accepted,
            last_observation: self.last_observation.as_deref(),
        }
    }
}

/// Machine document written to stderr for an operational failure.
#[derive(Debug, Serialize)]
pub(crate) struct DiagnosticDocument<'a> {
    /// Breaking-change counter for the watch documents.
    schema_version: &'static str,
    /// Document discriminator.
    kind: &'static str,
    /// Exit class name.
    class: &'static str,
    /// Stable code within the class.
    code: &'static str,
    /// Process exit code, repeated for consumers that see only the document.
    exit_code: u8,
    /// Whether repeating the invocation later may succeed.
    retryable: bool,
    /// UTC timestamp of the next quota opportunity.
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after: Option<&'a str>,
    /// Machine-safe message.
    message: &'a str,
    /// Accepted values for a rejected closed-set input.
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    accepted: &'a [String],
    /// Last state seen, for a timeout.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_observation: Option<&'a LastObservation>,
}

#[cfg(test)]
mod tests {
    //! Tests for diagnostic classes and documents.

    use super::{Diagnostic, DiagnosticClass};
    use rstest::rstest;

    #[rstest]
    #[case(DiagnosticClass::Usage, 2, "usage")]
    #[case(DiagnosticClass::Authentication, 3, "authentication")]
    #[case(DiagnosticClass::Superseded, 4, "superseded")]
    #[case(DiagnosticClass::ObservationUnavailable, 5, "observation_unavailable")]
    #[case(DiagnosticClass::Timeout, 8, "timeout")]
    #[case(DiagnosticClass::Interrupted, 130, "interrupted")]
    fn classes_map_to_documented_exit_codes(
        #[case] class: DiagnosticClass,
        #[case] code: u8,
        #[case] name: &str,
    ) {
        assert_eq!(class.exit_code(), code, "{name} must exit with {code}");
        assert_eq!(class.as_str(), name, "class name is a protocol identifier");
    }

    #[test]
    fn document_omits_human_detail_and_empty_accepted_values() {
        let diagnostic =
            Diagnostic::usage("invalid_timeout", "bad").with_human_detail("secret-ish detail");
        let json = serde_json::to_string(&diagnostic.document()).expect("document serializes");
        assert!(
            !json.contains("secret-ish"),
            "human detail must not reach the machine document: {json}"
        );
        assert!(
            !json.contains("accepted"),
            "an empty accepted list is omitted: {json}"
        );
    }

    #[test]
    fn document_lists_accepted_values() {
        let diagnostic = Diagnostic::usage("invalid_value", "bad")
            .with_accepted(vec!["auto".to_owned(), "poll".to_owned()]);
        let value = serde_json::to_value(diagnostic.document()).expect("document serializes");
        assert_eq!(
            value.get("accepted"),
            Some(&serde_json::json!(["auto", "poll"])),
            "accepted values must be enumerated"
        );
        assert_eq!(
            value.get("exit_code"),
            Some(&serde_json::json!(2)),
            "usage documents carry exit code 2"
        );
    }
}

#[cfg(test)]
mod context_contract {
    //! Keep the parser's public exit classes aligned with operational outcomes.
    use super::DiagnosticClass;
    use crate::agent_context::{agent_context, declarations};
    use crate::watch::reducer::Verdict;
    use clap::CommandFactory;

    /// Exhaustive even when a new diagnostic has no context declaration yet.
    fn class_index(class: DiagnosticClass) -> usize {
        match class {
            DiagnosticClass::Usage => 2,
            DiagnosticClass::Authentication => 3,
            DiagnosticClass::Superseded => 4,
            DiagnosticClass::ObservationUnavailable => 5,
            DiagnosticClass::Timeout => 6,
            DiagnosticClass::Interrupted => 7,
        }
    }

    #[test]
    fn context_publishes_the_operational_classes() {
        let context =
            agent_context(crate::Cli::command(), &declarations()).expect("command context");
        let output = context
            .commands
            .iter()
            .find(|command| command.path == ["vk", "watch"])
            .and_then(|command| command.output.as_ref())
            .expect("watch output contract");
        let names = output
            .exit_classes
            .iter()
            .map(|class| class.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names.first(),
            Some(&Verdict::Satisfied.as_str()),
            "success class"
        );
        assert_eq!(
            names.get(usize::from(Verdict::Failed.exit_code())),
            Some(&"checks_failed"),
            "negative verdict class"
        );
        let classes = [
            DiagnosticClass::Usage,
            DiagnosticClass::Authentication,
            DiagnosticClass::Superseded,
            DiagnosticClass::ObservationUnavailable,
            DiagnosticClass::Timeout,
            DiagnosticClass::Interrupted,
        ];
        assert_eq!(
            names.len(),
            classes.len() + 2,
            "each outcome needs exactly one class"
        );
        for class in classes {
            assert_eq!(
                names.get(class_index(class)),
                Some(&class.as_str()),
                "missing {class:?}"
            );
        }
    }
}
