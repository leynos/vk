//! Reconcile uncertain writes once and verify an accepted comment independently.

use super::{
    ApiComment, Comment, Failure, Intent, Listing, PostAttempt, ReplyApi, Stages, post_stage,
    recent_since,
};

impl Intent<'_> {
    /// Only an ambiguous transport outcome warrants one reconciliation read.
    pub(in crate::reply::service) async fn publish(
        &self,
        api: &impl ReplyApi,
        stages: &impl Stages,
    ) -> Result<(ApiComment, Option<&'static str>), Failure> {
        let attempt = PostAttempt::new(self.body);
        let write = api.post(&self.input.reference, self.target, &attempt);
        let result = post_stage(stages, &attempt, write).await?;
        let (posted, reconciliation) = match result {
            Ok(posted) => (posted, None),
            Err(error) if error.write_state == "unknown" => {
                let observed_at = self.observed_at.ok_or_else(|| {
                    let mut failure = unknown_with_retry(&error);
                    failure.set_reconciliation(Some("failed"));
                    failure
                })?;
                match self
                    .lookup(api, Listing::Recent(recent_since(observed_at)), stages)
                    .await
                {
                    Ok(Some(found)) => (found, Some("matched")),
                    Ok(None) => {
                        let mut failure = unknown_with_retry(&error);
                        failure.set_reconciliation(Some("missing"));
                        return Err(failure);
                    }
                    Err(recovery) => {
                        let mut failure = unknown_with_retry(&error);
                        failure.set_retry_after(
                            recovery.retry_after_seconds.or(failure.retry_after_seconds),
                        );
                        failure.set_reconciliation(Some("failed"));
                        return Err(failure);
                    }
                }
            }
            Err(error) => return Err(error),
        };
        self.verify(api, &posted.comment, stages)
            .await
            .map(|stored| (stored, reconciliation))
            .map_err(|mut failure| {
                failure.set_reconciliation(reconciliation);
                failure
            })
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
            error.set_reply_url(Some(posted.url.clone()));
            error.set_retry_after(cause.and_then(|cause| cause.retry_after_seconds));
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
    failure.set_retry_after(cause.retry_after_seconds);
    failure
}
