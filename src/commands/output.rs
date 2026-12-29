//! Render complete command results and classify failures at the stdout boundary.

use crate::printer::{print_reviews, write_thread};
use crate::reviews::{PullRequestReview, latest_reviews};
use crate::summary::{
    summarize_files, write_comments_banner, write_end_banner, write_start_banner, write_summary,
};
use crate::{Issue, ReviewThread, VkError};
use std::io::{self, ErrorKind, Write};
use termimad::MadSkin;

/// Only a reader that closed its pipe early can discard the remaining output.
pub(super) fn finish_output(result: io::Result<()>) -> Result<(), VkError> {
    match result {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => Err(VkError::Io(Box::new(error))),
        _ => Ok(()),
    }
}

/// Write the empty result with the same framing as a populated review.
pub(super) fn write_empty(
    out: &mut impl Write,
    files: &[String],
    comment: Option<u64>,
) -> io::Result<()> {
    write_start_banner(&mut *out)?;
    let msg = match (comment.is_some(), files.is_empty()) {
        (true, _) => "No unresolved comments in the requested discussion.",
        (false, true) => "No unresolved comments.",
        (false, false) => "No unresolved comments for the specified files.",
    };
    writeln!(out, "{msg}")?;
    write_end_banner(&mut *out)?;
    out.flush()
}

/// Stop on the first failed write, including the final flush.
pub(super) fn write_pr(
    out: &mut impl Write,
    threads: &[ReviewThread],
    reviews: Vec<PullRequestReview>,
) -> io::Result<()> {
    write_start_banner(&mut *out)?;
    write_summary(&mut *out, &summarize_files(threads))?;
    let skin = MadSkin::default();
    print_reviews(&mut *out, &skin, &latest_reviews(reviews))?;
    write_comments_banner(out)?;
    for thread in threads {
        write_thread(&mut *out, &skin, thread)?;
    }
    write_end_banner(&mut *out)?;
    out.flush()
}

/// Use the terminal layout for both Markdown fields while retaining I/O errors.
pub(super) fn write_issue(out: &mut impl Write, issue: &Issue) -> io::Result<()> {
    let skin = MadSkin::default();
    write!(out, "{}", skin.term_text(&format!("**{}**", issue.title)))?;
    write!(out, "{}", skin.term_text(&issue.body))?;
    writeln!(out)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    //! Fail every individual write and flush in turn.
    use super::*;
    use rstest::rstest;

    struct Probe {
        calls: usize,
        last_flush: Option<usize>,
        fail_at: usize,
        kind: ErrorKind,
    }

    impl Probe {
        fn record(&mut self) -> io::Result<()> {
            self.calls += 1;
            if self.calls == self.fail_at {
                Err(self.kind.into())
            } else {
                Ok(())
            }
        }
    }

    impl Write for Probe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.record()?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.last_flush = Some(self.calls + 1);
            self.record()
        }
    }

    fn assert_failures(kind: ErrorKind, render: impl Fn(&mut Probe) -> io::Result<()>) {
        let mut probe = Probe {
            calls: 0,
            last_flush: None,
            fail_at: 0,
            kind,
        };
        render(&mut probe).expect("baseline rendering must succeed");
        assert!(probe.calls > 1, "render content before flushing");
        assert_eq!(
            probe.last_flush,
            Some(probe.calls),
            "each renderer must flush after its final write"
        );
        for index in 1..=probe.calls {
            probe.calls = 0;
            probe.fail_at = index;
            let result = finish_output(render(&mut probe));
            assert_eq!(probe.calls, index, "stop on failure at call {index}");
            match (kind, result) {
                (ErrorKind::BrokenPipe, Ok(())) => {}
                (ErrorKind::Other, Err(VkError::Io(error))) if error.kind() == kind => {}
                (_, result) => panic!("wrong classification for {kind:?} at {index}: {result:?}"),
            }
        }
    }

    #[rstest]
    #[case(ErrorKind::BrokenPipe)]
    #[case(ErrorKind::Other)]
    fn classify_output_failures(#[case] kind: ErrorKind) {
        let issue = Issue {
            title: "Title".into(),
            body: "Body".into(),
        };
        assert_failures(kind, |out| write_issue(out, &issue));
        assert_failures(kind, |out| write_empty(out, &[], None));
        let data: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/review_threads_multiple_files.json"
        ))
        .expect("valid thread fixture");
        let threads: Vec<ReviewThread> = serde_json::from_value(
            data.pointer("/data/repository/pullRequest/reviewThreads/nodes")
                .expect("fixture has review threads")
                .clone(),
        )
        .expect("fixture contains threads");
        assert!(!threads.is_empty(), "exercise thread output");
        let review = PullRequestReview {
            body: "Looks good".into(),
            submitted_at: None,
            state: "APPROVED".into(),
            author: None,
        };
        assert_failures(kind, |out| write_pr(out, &threads, vec![review.clone()]));
    }
}
