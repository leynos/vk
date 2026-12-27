//! Transcript logging for GraphQL requests.

use serde_json::Value;
use serde_json::json;
use tracing::warn;
use vk_graphql::GraphQlHttpResponse;
use vk_graphql::{BODY_SNIPPET_LEN, snippet};
use vk_graphql::{TranscriptFailure, record_transcript_failure};

/// Prepared transcript sink owned by a direct-client composition root.
#[derive(Clone)]
pub struct PreparedTranscript(
    std::sync::Arc<std::sync::Mutex<std::io::BufWriter<cap_std::fs::File>>>,
);

impl PreparedTranscript {
    /// Open a transcript before passing it to a side-effect-free client constructor.
    ///
    /// # Errors
    ///
    /// Returns a typed file creation failure.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use crate::api::{GraphQLClient, GraphQlError, PreparedTranscript};
    /// # fn demo(path: &std::path::Path) -> Result<(), GraphQlError> {
    /// let transcript = PreparedTranscript::open(path)?;
    /// let client = GraphQLClient::new("token", Some(transcript))?;
    /// # let _ = client;
    /// # Ok(())
    /// # }
    /// ```
    pub fn open(path: &std::path::Path) -> Result<Self, crate::api::GraphQlError> {
        let file = crate::fs_access::create_file(path)
            .map_err(|source| crate::api::GraphQlError::TranscriptIo(Box::new(source)))?;
        Ok(Self(std::sync::Arc::new(std::sync::Mutex::new(
            std::io::BufWriter::new(file),
        ))))
    }
}

/// One failure encountered while recording a transcript entry.
enum TranscriptWriteError {
    /// Acquiring the writer lock failed.
    Lock(String),
    /// Writing the entry failed.
    Write(std::io::Error),
    /// Flushing the writer failed.
    Flush(std::io::Error),
}

impl TranscriptWriteError {
    /// Return the fixed failure stage for metrics and structured diagnostics.
    const fn failure(&self) -> TranscriptFailure {
        match self {
            Self::Lock(_) => TranscriptFailure::Lock,
            Self::Write(_) => TranscriptFailure::Write,
            Self::Flush(_) => TranscriptFailure::Flush,
        }
    }
}

impl std::fmt::Display for TranscriptWriteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lock(error) => write!(formatter, "locking transcript: {error}"),
            Self::Write(error) => write!(formatter, "writing transcript: {error}"),
            Self::Flush(error) => write!(formatter, "flushing transcript: {error}"),
        }
    }
}

impl PreparedTranscript {
    /// Write the request and response to the transcript if enabled.
    pub(super) async fn log_transcript(
        &self,
        payload: &serde_json::Value,
        operation: &str,
        resp: &GraphQlHttpResponse,
    ) {
        let entry = serde_json::to_string(&json!({
            "operation": operation,
            "status": resp.status(),
            "request": payload,
            "response": snippet(&String::from_utf8_lossy(resp.body()), BODY_SNIPPET_LEN)
        }))
        .map_err(|error| {
            record_transcript_failure(TranscriptFailure::Serialization);
            warn!(%operation, stage = "serialization", %error, "failed to record GraphQL transcript");
        });
        let Ok(entry) = entry else {
            return;
        };
        let transcript = std::sync::Arc::clone(&self.0);
        let result = tokio::task::spawn_blocking(move || {
            use std::io::Write as _;

            let mut writer = transcript
                .lock()
                .map_err(|error| TranscriptWriteError::Lock(error.to_string()))?;
            writeln!(writer, "{entry}").map_err(TranscriptWriteError::Write)?;
            writer.flush().map_err(TranscriptWriteError::Flush)
        })
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                record_transcript_failure(error.failure());
                warn!(%operation, stage = error.failure().label(), %error, "failed to record GraphQL transcript");
            }
            Err(error) => {
                record_transcript_failure(TranscriptFailure::Write);
                warn!(%operation, stage = "write", %error, "failed to record GraphQL transcript");
            }
        }
    }
}

use vk_graphql::ResponseObserver;
impl ResponseObserver for PreparedTranscript {
    async fn observe(&self, payload: &Value, operation: &str, response: &GraphQlHttpResponse) {
        self.log_transcript(payload, operation, response).await;
    }
}
