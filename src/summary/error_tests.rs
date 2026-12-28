//! Summary write failures at the injected writer and trace boundaries.

use std::io::{self, ErrorKind, Write};
use std::sync::{Arc, Mutex};

use rstest::rstest;

use super::{report_summary_write_error, write_summary};

struct FailingWriter(ErrorKind);

impl Write for FailingWriter {
    fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(self.0, "controlled summary failure"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
struct TraceWriter(Arc<Mutex<Vec<u8>>>);

impl Write for TraceWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("trace capture lock poisoned"))?
            .write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[rstest]
#[case::broken_pipe(ErrorKind::BrokenPipe, false)]
#[case::other_write_error(ErrorKind::Other, true)]
fn summary_write_error_traces_only_non_pipe_failures(
    #[case] kind: ErrorKind,
    #[case] should_trace: bool,
) {
    let summary = [("src/lib.rs".to_owned(), 1)];
    let error = write_summary(FailingWriter(kind), &summary)
        .expect_err("nonempty summary must try the failing writer");
    assert_eq!(error.kind(), kind, "writer error kind must survive");

    let buffer = Arc::new(Mutex::new(Vec::new()));
    let capture = TraceWriter(Arc::clone(&buffer));
    let subscriber = tracing_subscriber::fmt::Subscriber::builder()
        .with_writer(move || capture.clone())
        .with_max_level(tracing::Level::ERROR)
        .with_ansi(false)
        .without_time()
        .finish();
    tracing::subscriber::with_default(subscriber, || report_summary_write_error(&error));

    let captured = String::from_utf8(buffer.lock().expect("read trace capture").clone())
        .expect("trace must be UTF-8");
    assert_eq!(
        !captured.is_empty(),
        should_trace,
        "unexpected trace for {kind:?}: {captured}"
    );
    if should_trace {
        assert!(
            captured.contains("Failed to write summary")
                && captured.contains("controlled summary failure")
                && captured.contains("ERROR"),
            "trace must name the failure and severity: {captured}"
        );
    }
}
