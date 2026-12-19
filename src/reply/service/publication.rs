//! Duplicate placement, single dispatch and independent read-back verification.

use super::{ApiComment, Comment, CommentKind, Failure, Listing, ReplyApi, RunInput};
use crate::reply::runtime::{self, Cancel, Instant};
use std::cell::{Cell, RefCell};

/// Observable write phases independent of parsing the POST response body.
pub(crate) struct PostAttempt<'a> {
    /// The one composed message authorized for this request.
    pub(crate) body: &'a str,
    /// Stays available to the caller when cancellation drops the future.
    phase: Cell<PostPhase>,
    /// Definite HTTP refusal received before response-body decoding.
    refusal: RefCell<Option<Failure>>,
}

/// Last observed stage of the one attempted write.
#[derive(Clone, Copy)]
enum PostPhase {
    /// The write future has not been polled.
    Idle,
    /// The transport may have sent request bytes.
    Dispatched,
    /// GitHub returned HTTP 201.
    Accepted,
    /// GitHub returned a definitive 4xx rejection.
    Rejected,
}

impl<'a> PostAttempt<'a> {
    /// Start before the POST future is first polled.
    fn new(body: &'a str) -> Self {
        Self {
            body,
            phase: Cell::new(PostPhase::Idle),
            refusal: RefCell::new(None),
        }
    }
    /// The HTTP request future has started and may have sent bytes.
    pub(crate) fn dispatched(&self) {
        self.phase.set(PostPhase::Dispatched);
    }
    /// GitHub returned HTTP 201, so a comment is known to exist.
    pub(crate) fn accepted(&self) {
        self.phase.set(PostPhase::Accepted);
    }
    /// Preserve a definite refusal even when decoding or cancellation fails.
    pub(crate) fn rejected(&self, failure: Failure) {
        self.refusal.replace(Some(failure));
        self.phase.set(PostPhase::Rejected);
    }
    /// Return the definitive refusal once for request-local timeout handling.
    pub(crate) fn take_refusal(&self) -> Option<Failure> {
        self.refusal.borrow_mut().take()
    }
    /// Snapshot the phase when a timeout or interruption cancels the future.
    fn phase(&self) -> PostPhase {
        self.phase.get()
    }
}

/// Stable expectations shared by duplicate detection, posting and verification.
pub(super) struct Intent<'a> {
    /// Validated command inputs.
    pub(super) input: &'a RunInput,
    /// Referenced author and thread, distinct from any earlier reply.
    pub(super) target: &'a Comment,
    /// Composed text including the tracking identifier.
    pub(super) body: &'a str,
    /// Expected writer for a new comment.
    pub(super) login: &'a str,
    /// Date returned by the target read, needed only after an ambiguous write.
    pub(super) server_date: Option<&'a str>,
}

impl Intent<'_> {
    /// A matching body in a different review thread cannot discharge this request.
    fn matches(&self, comment: &Comment) -> bool {
        let placed = match self.target.kind {
            CommentKind::Issue => comment.number == self.target.number,
            CommentKind::Inline => {
                comment.number == self.target.number
                    && comment.root_id == Some(self.target.root_id())
                    && comment.id != self.target.root_id()
            }
        };
        placed && comment.body.replace("\r\n", "\n").trim_end() == self.body
    }

    /// Only a complete listing can establish absence. An exact match beats a bot echo.
    pub(super) async fn lookup(
        &self,
        api: &impl ReplyApi,
        listing: Listing<'_>,
        cancel: &Cancel,
    ) -> Result<Option<ApiComment>, Failure> {
        let required_writer = match listing {
            Listing::All => None,
            Listing::Recent(_) => Some(self.login),
        };
        let operation = api.list(&self.input.reference, self.target.number, listing);
        let comments = runtime::stage(self.input.deadline, "duplicate_check", operation, cancel)
            .await
            .map_err(|error| match error.class {
                "authentication" | "rate_limited" | "timeout" | "interrupted" => error,
                _ => Failure::unverified("duplicate_check_incomplete", "not_posted"),
            })?;
        self.select(comments, required_writer)
    }

    /// Select a correctly placed original ahead of echoes and copied text.
    fn select(
        &self,
        comments: Vec<ApiComment>,
        required_writer: Option<&str>,
    ) -> Result<Option<ApiComment>, Failure> {
        let mut conflict = false;
        for candidate in comments {
            if self.matches(&candidate.comment)
                && required_writer
                    .is_none_or(|login| candidate.comment.author.eq_ignore_ascii_case(login))
            {
                return Ok(Some(candidate));
            }
            conflict |= candidate.comment.body.contains(&self.input.tracking_id);
        }
        if conflict {
            Err(Failure::usage("tracking_id_conflict"))
        } else {
            Ok(None)
        }
    }

    /// Only an ambiguous transport outcome warrants one reconciliation read.
    pub(super) async fn publish(
        &self,
        api: &impl ReplyApi,
        cancel: &Cancel,
    ) -> Result<ApiComment, Failure> {
        let attempt = PostAttempt::new(self.body);
        let write = api.post(&self.input.reference, self.target, &attempt);
        let result = post_stage(self.input.deadline, &attempt, write, cancel.clone()).await?;
        let posted = match result {
            Ok(posted) => posted,
            Err(error) if error.write_state == "unknown" => {
                let date = self.server_date.ok_or_else(|| unknown_with_retry(&error))?;
                match self.lookup(api, Listing::Recent(date), cancel).await {
                    Ok(Some(found)) => found,
                    Ok(None) => return Err(unknown_with_retry(&error)),
                    Err(recovery) => {
                        let mut failure = unknown_with_retry(&error);
                        failure.retry_after_seconds =
                            recovery.retry_after_seconds.or(failure.retry_after_seconds);
                        return Err(failure);
                    }
                }
            }
            Err(error) => return Err(error),
        };
        self.verify(api, &posted.comment, cancel).await
    }

    /// A 201 or reconciled write stays posted even if verification is interrupted.
    async fn verify(
        &self,
        api: &impl ReplyApi,
        posted: &Comment,
        cancel: &Cancel,
    ) -> Result<ApiComment, Failure> {
        let read = api.read_back(&self.input.reference, posted.id);
        let failure = |code, cause: Option<&Failure>| {
            let mut error = Failure::unverified(code, "posted");
            error.reply_url = Some(posted.url.clone());
            error.retry_after_seconds = cause.and_then(|cause| cause.retry_after_seconds);
            error
        };
        let stored = runtime::stage(self.input.deadline, "read_back", read, cancel)
            .await
            .map_err(|cause| failure("read_back_failed", Some(&cause)))?;
        let comment = &stored.comment;
        let same_comment = comment.id == posted.id && comment.url == posted.url;
        let same_author = comment.author.eq_ignore_ascii_case(self.login);
        let same_write = same_comment && same_author;
        if !same_write || !self.matches(comment) {
            return Err(failure("read_back_mismatch", None));
        }
        Ok(stored)
    }
}

/// An empty reconciliation response cannot establish that a write failed.
fn unknown() -> Failure {
    Failure::unverified("write_outcome_unknown", "unknown")
}

/// Preserve a server retry hint without changing an uncertain write's class.
fn unknown_with_retry(cause: &Failure) -> Failure {
    let mut failure = unknown();
    failure.retry_after_seconds = cause.retry_after_seconds;
    failure
}

/// Preserve the last known write phase when a stage loses its future.
fn classify_cancel(attempt: &PostAttempt<'_>, error: Failure) -> Failure {
    match attempt.phase() {
        PostPhase::Idle => error,
        PostPhase::Accepted => Failure::unverified("post_response_invalid", "posted"),
        PostPhase::Dispatched => unknown(),
        PostPhase::Rejected => attempt
            .take_refusal()
            .unwrap_or_else(|| Failure::new("failed", "rejected")),
    }
}

#[cfg(test)]
mod tests;

/// Bound the write while preserving whether its future was polled and whether 201 arrived.
async fn post_stage<T>(
    deadline: Instant,
    attempt: &PostAttempt<'_>,
    write: impl Future<Output = Result<T, Failure>>,
    cancellation: impl Future<Output = ()>,
) -> Result<Result<T, Failure>, Failure> {
    runtime::bounded(deadline, "post", write, cancellation)
        .await
        .map_err(|error| classify_cancel(attempt, error))
}
