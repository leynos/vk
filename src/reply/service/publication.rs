//! Duplicate placement, single dispatch and independent read-back verification.

use super::{ApiComment, Comment, CommentKind, Failure, ReplyApi, RunInput, stage};
use tokio::time::Instant;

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
        recent: bool,
    ) -> Result<Option<ApiComment>, Failure> {
        let listing = api.list(&self.input.reference, self.target.number, recent);
        let comments = stage(self.input.deadline, "duplicate_check", listing)
            .await
            .map_err(|error| match error.exit_code {
                3 | 6 | 8 | 130 => error,
                _ => Failure::unverified("duplicate_check_incomplete", "not_posted"),
            })?;
        let mut conflict = false;
        for candidate in comments {
            if self.matches(&candidate.comment) {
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
    pub(super) async fn publish(&self, api: &impl ReplyApi) -> Result<ApiComment, Failure> {
        if Instant::now() >= self.input.deadline {
            return Err(Failure::new("timeout", "deadline_exceeded", 8));
        }
        let write = api.post(&self.input.reference, self.target, self.body);
        let posted = match stage(self.input.deadline, "post", write).await {
            Ok(posted) => posted,
            Err(error) if matches!(error.exit_code, 8 | 130) => return Err(unknown()),
            Err(error) if error.write_state == "unknown" => self
                .lookup(api, true)
                .await
                .ok()
                .flatten()
                .filter(|found| found.comment.author.eq_ignore_ascii_case(self.login))
                .ok_or_else(unknown)?,
            Err(error) => return Err(error),
        };
        self.verify(api, &posted.comment).await
    }

    /// A 201 or reconciled write stays posted even if verification is interrupted.
    async fn verify(&self, api: &impl ReplyApi, posted: &Comment) -> Result<ApiComment, Failure> {
        let read = api.read_back(&self.input.reference, posted.id);
        let failure = |code| {
            let mut error = Failure::unverified(code, "posted");
            error.reply_url = Some(posted.url.clone());
            error
        };
        let stored = stage(self.input.deadline, "read_back", read)
            .await
            .map_err(|_| failure("read_back_failed"))?;
        let comment = &stored.comment;
        let same_comment = comment.id == posted.id && comment.url == posted.url;
        let same_author = comment.author.eq_ignore_ascii_case(self.login);
        let same_write = same_comment && same_author;
        if !same_write || !self.matches(comment) {
            return Err(failure("read_back_mismatch"));
        }
        Ok(stored)
    }
}

/// An empty reconciliation response cannot establish that a write failed.
fn unknown() -> Failure {
    Failure::unverified("write_outcome_unknown", "unknown")
}
