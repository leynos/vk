//! Reconcile uncertain writes once and verify an accepted comment independently.

use super::{
    ApiComment, Comment, Failure, Intent, Listing, PostAttempt, ReplyApi, Stages, post_stage,
};

impl Intent<'_> {
    /// Only an ambiguous transport outcome warrants one reconciliation read.
    pub(in crate::reply::service) async fn publish(
        &self,
        api: &impl ReplyApi,
        stages: &impl Stages,
    ) -> Result<ApiComment, Failure> {
        let attempt = PostAttempt::new(self.body);
        let write = api.post(&self.input.reference, self.target, &attempt);
        let result = post_stage(stages, &attempt, write).await?;
        let posted = match result {
            Ok(posted) => posted,
            Err(error) if error.write_state == "unknown" => {
                stages.reconciliation("started");
                let date = self.server_date.ok_or_else(|| {
                    stages.reconciliation("failed");
                    unknown_with_retry(&error)
                })?;
                match self.lookup(api, Listing::Recent(date), stages).await {
                    Ok(Some(found)) => {
                        stages.reconciliation("matched");
                        found
                    }
                    Ok(None) => {
                        stages.reconciliation("missing");
                        return Err(unknown_with_retry(&error));
                    }
                    Err(recovery) => {
                        stages.reconciliation("failed");
                        let mut failure = unknown_with_retry(&error);
                        failure.retry_after_seconds =
                            recovery.retry_after_seconds.or(failure.retry_after_seconds);
                        return Err(failure);
                    }
                }
            }
            Err(error) => return Err(error),
        };
        self.verify(api, &posted.comment, stages).await
    }

    /// A 201 or reconciled write stays posted even if verification is interrupted.
    async fn verify(
        &self,
        api: &impl ReplyApi,
        posted: &Comment,
        stages: &impl Stages,
    ) -> Result<ApiComment, Failure> {
        let read = api.read_back(&self.input.reference, posted.id);
        let failure = |code, cause: Option<&Failure>| {
            let mut error = Failure::unverified(code, "posted");
            error.reply_url = Some(posted.url.clone());
            error.retry_after_seconds = cause.and_then(|cause| cause.retry_after_seconds);
            error
        };
        let stored = stages
            .stage("read_back", read)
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
pub(super) fn unknown() -> Failure {
    Failure::unverified("write_outcome_unknown", "unknown")
}

/// Preserve a server retry hint without changing an uncertain write's class.
fn unknown_with_retry(cause: &Failure) -> Failure {
    let mut failure = unknown();
    failure.retry_after_seconds = cause.retry_after_seconds;
    failure
}
