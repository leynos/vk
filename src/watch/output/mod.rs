//! Render watch outcomes for a person or a machine.
//!
//! Machine framing writes exactly one document and a newline to one stream.
//! Human framing writes sanitized text. Neither depends on a terminal.

pub(crate) mod human;

/// Count a bounded presentation independently of its underlying evidence.
struct Window {
    /// Matching records before the presentation limit.
    total: usize,
    /// Records included in this response.
    returned: usize,
}

impl Window {
    /// Apply a limit without changing the verdict input.
    fn new(total: usize, limit: usize) -> Self {
        Self {
            total,
            returned: total.min(limit),
        }
    }

    /// Limit the ordered records to the advertised count.
    fn visible<I: Iterator>(&self, items: I) -> std::iter::Take<I> {
        items.take(self.returned)
    }

    /// Count records omitted from the display.
    const fn hidden(&self) -> usize {
        self.total - self.returned
    }
}
pub(crate) mod result;
pub(crate) mod stream;

use std::io::{self, Write};
use std::time::Duration;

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
    if let Some(when) = &diagnostic.retry_after {
        writeln!(stderr, "Retry after {when}")?;
    }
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

/// How long a progress sink stays silent before it says the watch is alive.
pub(crate) const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(300);

/// Tracks how long a progress sink has written nothing, so that a long
/// wait can be told from a process that has hung.
///
/// Owned by the two progress sinks; the driver tells them the time.
///
/// # Examples
///
/// ```ignore
/// let mut silence = Silence::default();
/// assert!(!silence.is_heartbeat_due(Duration::ZERO));
/// assert!(silence.is_heartbeat_due(HEARTBEAT_INTERVAL));
/// ```
#[derive(Debug, Default)]
pub(crate) struct Silence {
    /// Monotonic time of the first idle moment since the last write or
    /// heartbeat.
    since: Option<Duration>,
}

impl Silence {
    /// Note that something was written.
    pub(crate) const fn end(&mut self) {
        self.since = None;
    }

    /// Whether a heartbeat is due at `elapsed`; saying so starts the next
    /// interval.
    pub(crate) fn is_heartbeat_due(&mut self, elapsed: Duration) -> bool {
        let since = *self.since.get_or_insert(elapsed);
        let is_due = elapsed.saturating_sub(since) >= HEARTBEAT_INTERVAL;
        if is_due {
            self.since = Some(elapsed);
        }
        is_due
    }
}

#[cfg(test)]
mod tests {
    //! Tests for diagnostic framing and heartbeat timing.

    use std::time::Duration;

    use super::{HEARTBEAT_INTERVAL, Silence, Window, write_diagnostic};
    use crate::watch::diagnostic::Diagnostic;
    use crate::watch::plan::OutputMode;

    proptest::proptest! {
        #[test]
        fn presentation_window_conserves_records(total in 0usize..=10_000, limit in 0usize..=10_000) {
            let window = Window::new(total, limit);
            proptest::prop_assert_eq!(window.returned, total.min(limit));
            proptest::prop_assert!(window.returned <= total && window.returned <= limit);
            proptest::prop_assert_eq!(window.visible(0..total).count(), window.returned);
            proptest::prop_assert_eq!(window.hidden() + window.returned, total);
        }
    }

    /// Render a diagnostic to a string in `mode`.
    fn render(mode: OutputMode, diagnostic: &Diagnostic) -> String {
        let mut buffer = Vec::new();
        write_diagnostic(mode, diagnostic, &mut buffer).expect("writing to memory succeeds");
        String::from_utf8(buffer).expect("output is UTF-8")
    }

    #[rstest::rstest]
    #[case(None)]
    #[case(Some("1970-01-01T00:01:00Z"))]
    fn retry_deadline_is_rendered_only_when_known(#[case] when: Option<&str>) {
        let mut diagnostic = Diagnostic::usage("cooldown", "wait");
        diagnostic.retry_after = when.map(Box::<str>::from);
        let human = render(OutputMode::Human, &diagnostic);
        assert_eq!(
            human.contains("Retry after 1970-01-01T00:01:00Z"),
            when.is_some(),
            "human output must preserve the known deadline: {human}"
        );
        assert_eq!(
            human.contains("Retry after"),
            when.is_some(),
            "unknown deadlines omit the human line: {human}"
        );
        let json: serde_json::Value =
            serde_json::from_str(&render(OutputMode::Json, &diagnostic)).expect("diagnostic JSON");
        assert_eq!(
            json.get("retry_after").and_then(serde_json::Value::as_str),
            when,
            "JSON must omit unknown deadlines and preserve known deadlines"
        );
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

    #[test]
    fn a_heartbeat_is_due_after_each_interval_of_silence_and_not_before() {
        let minutes = |count: u64| Duration::from_secs(count * 60);
        let mut silence = Silence::default();
        let due: Vec<bool> = [1, 4, 6, 8, 11, 12]
            .map(|minute| silence.is_heartbeat_due(minutes(minute)))
            .to_vec();
        assert_eq!(
            due,
            [false, false, true, false, true, false],
            "one heartbeat per {HEARTBEAT_INTERVAL:?} of silence, counted from the first idle moment"
        );
        silence.end();
        assert!(
            !silence.is_heartbeat_due(minutes(30)),
            "a write starts the count again"
        );
    }
}
