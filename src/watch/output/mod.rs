//! Render watch outcomes for a person or a machine.
//!
//! Machine framing writes exactly one document and a newline to one stream.
//! Human framing writes sanitized text. Neither depends on a terminal.

pub(crate) mod human;
pub(crate) mod result;
pub(crate) mod stream;

use std::io::{self, Write};

use super::diagnostic::{Diagnostic, LastObservation};
use super::plan::OutputMode;
use super::sanitize::for_display;

/// Write `diagnostic` to the error stream in the requested framing.
///
/// # Errors
///
/// Returns the I/O error from the stream.
pub(crate) fn write_diagnostic(
    mode: OutputMode,
    diagnostic: &Diagnostic,
    stderr: &mut dyn Write,
) -> io::Result<()> {
    match mode {
        OutputMode::Json => {
            serde_json::to_writer(&mut *stderr, &diagnostic.document())?;
            stderr.write_all(b"\n")
        }
        OutputMode::Human => write_human_diagnostic(diagnostic, stderr),
    }
}

/// Write the human transcript form of a diagnostic.
fn write_human_diagnostic(diagnostic: &Diagnostic, stderr: &mut dyn Write) -> io::Result<()> {
    writeln!(
        stderr,
        "vk watch: {} [{}/{}]",
        for_display(&diagnostic.message),
        diagnostic.class.as_str(),
        diagnostic.code
    )?;
    if let Some(detail) = &diagnostic.human_detail {
        writeln!(stderr, "  {}", for_display(detail))?;
    }
    if !diagnostic.accepted.is_empty() {
        writeln!(stderr, "  accepted: {}", diagnostic.accepted.join(", "))?;
    }
    if let Some(last) = &diagnostic.last_observation {
        write_last_observation(last, stderr)?;
    }
    Ok(())
}

/// Describe the last state seen before a deadline expired.
fn write_last_observation(last: &LastObservation, stderr: &mut dyn Write) -> io::Result<()> {
    let Some(head_sha) = &last.head_sha else {
        return writeln!(stderr, "  nothing had been read from GitHub");
    };
    let counts = last.counts.unwrap_or_default();
    writeln!(
        stderr,
        "  last read: revision {}, {} satisfied, {} failed, {} pending, {} unknown",
        for_display(head_sha),
        counts.satisfied,
        counts.failed,
        counts.pending,
        counts.unknown
    )
}

#[cfg(test)]
mod tests {
    //! Tests for diagnostic framing.

    use super::write_diagnostic;
    use crate::watch::diagnostic::Diagnostic;
    use crate::watch::plan::OutputMode;

    /// Render a diagnostic to a string in `mode`.
    fn render(mode: OutputMode, diagnostic: &Diagnostic) -> String {
        let mut buffer = Vec::new();
        write_diagnostic(mode, diagnostic, &mut buffer).expect("writing to memory succeeds");
        String::from_utf8(buffer).expect("output is UTF-8")
    }

    #[test]
    fn machine_framing_is_one_document_and_a_newline() {
        let diagnostic = Diagnostic::usage("invalid_timeout", "line one\nline two");
        let text = render(OutputMode::Json, &diagnostic);
        assert_eq!(
            text.matches('\n').count(),
            1,
            "exactly one newline terminates the document: {text:?}"
        );
        let value: serde_json::Value =
            serde_json::from_str(&text).expect("stderr is one JSON document");
        assert_eq!(
            value.get("message"),
            Some(&serde_json::json!("line one\nline two")),
            "the message survives intact inside the JSON string"
        );
    }

    #[test]
    fn human_framing_is_sanitized_and_enumerates_choices() {
        let diagnostic = Diagnostic::usage("unsupported_resource", "bad \u{1b}[2J path")
            .with_accepted(vec!["pull".to_owned()])
            .with_human_detail("detail\u{7}");
        let text = render(OutputMode::Human, &diagnostic);
        assert!(
            !text.contains('\u{1b}') && !text.contains('\u{7}'),
            "control characters must not reach the terminal: {text:?}"
        );
        insta::assert_snapshot!(text, @r"
        vk watch: bad �[2J path [usage/unsupported_resource]
          detail�
          accepted: pull
        ");
    }
}
