//! JSON helpers used only by the watch process-test suites.

use crate::watch_support::WatchRun;

/// Look up `key` in a JSON document, yielding `null` when it is absent.
#[must_use]
pub fn field<'a>(document: &'a serde_json::Value, key: &str) -> &'a serde_json::Value {
    document.get(key).unwrap_or(&serde_json::Value::Null)
}

impl WatchRun {
    /// Parse stdout as exactly one JSON document followed by a newline.
    ///
    /// # Panics
    ///
    /// Panics when stdout is not one newline-terminated JSON document.
    #[must_use]
    pub fn stdout_document(&self) -> serde_json::Value {
        assert_eq!(
            self.stdout.matches('\n').count(),
            1,
            "stdout must hold exactly one line: {:?}",
            self.stdout
        );
        serde_json::from_str(&self.stdout).expect("stdout must be one JSON document")
    }
}
