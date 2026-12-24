//! Transcript logging for GraphQL requests.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::helpers::{BODY_SNIPPET_LEN, snippet};
use super::metrics::{TranscriptFailure, record_transcript_failure};
use serde_json::json;
use tracing::warn;

/// Shared writer for request and response transcripts.
pub(crate) type Transcript = Arc<Mutex<std::io::BufWriter<cap_std::fs::File>>>;

/// Open the transcript named by `path`, if any.
///
/// # Errors
///
/// Returns the I/O error encountered while creating or opening the file.
pub(crate) fn open_transcript(path: Option<PathBuf>) -> Result<Option<Transcript>, std::io::Error> {
    path.map(|path| {
        crate::fs_access::create_file(&path)
            .map(|file| Arc::new(Mutex::new(std::io::BufWriter::new(file))))
    })
    .transpose()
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

/// One GraphQL request and its response for transcript recording.
pub(crate) struct TranscriptEntry<'a> {
    /// Request payload sent to GitHub.
    pub(crate) payload: &'a serde_json::Value,
    /// GraphQL operation name.
    pub(crate) operation: &'a str,
    /// HTTP status returned by GitHub.
    pub(crate) status: u16,
    /// Response body text.
    pub(crate) body: &'a str,
}

/// Metadata-only entry for an App-authenticated request.
pub(crate) struct TranscriptMetadata<'a> {
    /// GraphQL operation name.
    pub(crate) operation: &'a str,
    /// HTTP status returned by GitHub.
    pub(crate) status: u16,
}

/// Write one request and its response to `transcript`, if enabled.
///
/// Only the GraphQL operation envelope and a bounded response snippet are
/// recorded; authorization headers and credentials are never passed here.
pub(crate) async fn write_transcript(transcript: Option<&Transcript>, entry: TranscriptEntry<'_>) {
    let Some(transcript) = transcript else {
        return;
    };
    let TranscriptEntry {
        payload,
        operation,
        status,
        body,
    } = entry;
    let value = json!({
        "operation": operation,
        "status": status,
        "request": payload,
        "response": snippet(body, BODY_SNIPPET_LEN)
    });
    write_entry(transcript, operation, &value).await;
}

/// Write only the operation and status for an App-authenticated request.
///
/// App responses stay out of transcripts so echoed credentials cannot reach
/// the transcript file.
pub(crate) async fn write_metadata_transcript(
    transcript: Option<&Transcript>,
    metadata: TranscriptMetadata<'_>,
) {
    let Some(transcript) = transcript else {
        return;
    };
    let TranscriptMetadata { operation, status } = metadata;
    let value = json!({ "operation": operation, "status": status });
    write_entry(transcript, operation, &value).await;
}

/// Serialize and append one transcript value.
async fn write_entry(transcript: &Transcript, operation: &str, value: &serde_json::Value) {
    let entry = serde_json::to_string(value).map_err(|error| {
        record_transcript_failure(TranscriptFailure::Serialization);
        warn!(%operation, stage = "serialization", %error, "failed to record GraphQL transcript");
    });
    let Ok(entry) = entry else {
        return;
    };
    let transcript = Arc::clone(transcript);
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
