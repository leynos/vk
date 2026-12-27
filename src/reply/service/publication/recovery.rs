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
        context: &mut crate::reply::outcome::RecoveryContext,
    ) -> Result<(ApiComment, Option<crate::reply::outcome::Reconciliation>), Failure> {
        let (posted, reconciliation) = self.dispatch(api, stages, context).await?;
        context.reply_url = Some(posted.comment.url.clone());
        self.verify(api, &posted.comment, stages)
            .await
            .map(|stored| (stored, reconciliation))
            .map_err(|mut failure| {
                failure.set_reconciliation(reconciliation);
                failure
            })
    }

    /// Submit once. A cancelled stage retains its phase and stops here.
    async fn dispatch(
        &self,
        api: &impl ReplyApi,
        stages: &impl Stages,
        context: &mut crate::reply::outcome::RecoveryContext,
    ) -> Result<(ApiComment, Option<crate::reply::outcome::Reconciliation>), Failure> {
        let attempt = PostAttempt::new(self.body);
        let write = api.prepare_post(&self.input.reference, self.target, &attempt)?;
        let result = post_stage(stages, &attempt, write).await;
        context.reply_url = attempt.accepted_url.take();
        match result? {
            Ok(posted) => Ok((posted, None)),
            Err(error) if error.write_state == crate::reply::outcome::WriteState::Unknown => self
                .reconcile(api, stages)
                .await
                .map(|found| (found, Some(crate::reply::outcome::Reconciliation::Matched)))
                .map_err(|miss| miss.into_failure(error.retry_after_seconds)),
            Err(error) => Err(error),
        }
    }

    /// Search only when the server provided a trustworthy time anchor.
    async fn reconcile(
        &self,
        api: &impl ReplyApi,
        stages: &impl Stages,
    ) -> Result<ApiComment, RecoveryMiss> {
        let observed = self.observed_at.ok_or(RecoveryMiss::Failed(None))?;
        self.lookup(api, Listing::Recent(recent_since(observed)), stages)
            .await
            .map_err(|error| RecoveryMiss::Failed(error.retry_after_seconds))?
            .ok_or(RecoveryMiss::Missing)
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
            let mut error = Failure::unverified(code, crate::reply::outcome::WriteState::Posted);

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
    Failure::unverified(
        "write_outcome_unknown",
        crate::reply::outcome::WriteState::Unknown,
    )
}

/// Neither outcome proves that the remote write was refused.
enum RecoveryMiss {
    /// A complete search found no matching reply.
    Missing,
    /// The search could not finish, possibly with a new retry hint.
    Failed(Option<u64>),
}

impl RecoveryMiss {
    /// Prefer the newest available delay without authorizing another POST.
    fn into_failure(self, original_delay: Option<u64>) -> Failure {
        let (outcome, delay) = match self {
            Self::Missing => (
                crate::reply::outcome::Reconciliation::Missing,
                original_delay,
            ),
            Self::Failed(delay) => (
                crate::reply::outcome::Reconciliation::Failed,
                delay.or(original_delay),
            ),
        };
        let mut failure = unknown();
        failure.set_retry_after(delay);
        failure.set_reconciliation(Some(outcome));
        failure
    }
}

#[cfg(test)]
mod tests {
    //! Preserve uncertainty across both unsuccessful recovery outcomes.
    use super::RecoveryMiss;

    #[rstest::rstest]
    #[case(RecoveryMiss::Missing, "missing", Some(30))]
    #[case(RecoveryMiss::Failed(None), "failed", Some(30))]
    #[case(RecoveryMiss::Failed(Some(60)), "failed", Some(60))]
    fn recovery_miss_preserves_uncertainty(
        #[case] miss: RecoveryMiss,
        #[case] outcome: &str,
        #[case] delay: Option<u64>,
    ) {
        let failure = miss.into_failure(Some(30));
        assert_eq!(
            failure
                .reconciliation
                .map(crate::reply::outcome::Reconciliation::as_str),
            Some(outcome),
            "wrong recovery observation"
        );
        assert_eq!(
            failure.write_state.as_str(),
            "unknown",
            "absence cannot establish refusal"
        );
        assert_eq!(
            failure.retry_after_seconds, delay,
            "use the newest available hint"
        );
        assert!(!failure.retryable, "a delay cannot authorize another POST");
    }
}
