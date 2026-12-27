//! Orchestrate one reply and verify the remote result.

use super::{Comment, CommentKind, ComposeOptions, Failure, Reference, compose_message};
use std::{
    future::Future,
    time::{Duration, SystemTime},
};
mod publication;
use publication::Intent;
pub(crate) use publication::PostAttempt;
#[cfg(test)]
mod tests;

/// One bounded effect runner supplied by the invocation adapter.
pub(crate) trait Stages {
    /// Await an operation while enforcing the caller's deadline and cancellation.
    async fn bounded<T>(
        &self,
        name: &'static str,
        operation: impl Future<Output = T>,
    ) -> Result<T, Failure>;

    /// Preserve the operation's own failure after the runtime boundary succeeds.
    async fn stage<T>(
        &self,
        name: &'static str,
        operation: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        self.bounded(name, operation).await?
    }
}

/// Maximum number of listing pages permitted before absence is inconclusive.
pub(crate) const MAX_PAGES: u32 = 20;
/// Server clock allowance when checking whether an uncertain write landed.
const RECONCILIATION_SKEW: Duration = Duration::from_secs(60);

/// Start the bounded recovery search before the target observation.
fn recent_since(observed_at: SystemTime) -> SystemTime {
    observed_at
        .checked_sub(RECONCILIATION_SKEW)
        .unwrap_or(observed_at)
}

/// Domain facts established by a successful preview or verified write.
pub(crate) struct Completion {
    /// The comment selected by the caller.
    pub(crate) target: Comment,
    /// Independently verified stored reply, if this was a write.
    pub(crate) reply: Option<ApiComment>,
    /// Repository of the selected comment.
    pub(crate) repository: String,
    /// Correlation identifier in the composed body.
    pub(crate) tracking_id: String,
    /// Whether the composed trailer requests a response.
    pub(crate) response_requested: bool,
    /// Whether the posting account wrote the target.
    pub(crate) author_is_reply_author: bool,
    /// Whether an earlier matching reply satisfied the request.
    pub(crate) deduplicated: bool,
    /// Composed message for a preview, absent for a verified write.
    pub(crate) preview: Option<String>,
    /// Verified posting login, present for a preview only.
    pub(crate) posting_login: Option<String>,
    /// Outcome of a recovery listing when one was needed.
    pub(crate) reconciliation: Option<crate::reply::outcome::Reconciliation>,
}

impl Completion {
    /// Attach the stored comment after read-back or duplicate verification.
    fn verified(
        mut self,
        stored: ApiComment,
        deduplicated: bool,
        reconciliation: Option<crate::reply::outcome::Reconciliation>,
    ) -> Self {
        self.reply = Some(stored);
        self.deduplicated = deduplicated;
        self.reconciliation = reconciliation;
        self
    }
}

/// Prepared command data. The caller validates body and reference before constructing it.
pub(crate) struct RunInput {
    /// Validated target reference.
    pub(crate) reference: Reference,
    /// Normalized caller message.
    pub(crate) body: String,
    /// Correlation identifier.
    pub(crate) tracking_id: String,
    /// Whether the caller supplied that identifier.
    pub(crate) explicit_tracking_id: bool,
    /// Message composition options.
    pub(crate) options: ComposeOptions,
    /// Show the composed message without writing.
    pub(crate) dry_run: bool,
}

/// A comment returned by the GitHub adapter.
pub(crate) struct ApiComment {
    /// Comment returned by the API.
    pub(crate) comment: Comment,
    /// Server creation timestamp.
    pub(crate) created_at: String,
}

/// Scope of a complete discussion listing.
#[derive(Clone, Copy)]
pub(crate) enum Listing {
    /// Search all eligible pages up to `MAX_PAGES`; exceeding it is inconclusive.
    All,
    /// Search from the domain-computed observation cutoff.
    Recent(SystemTime),
}

/// The only external operations the reply use case requires.
pub(crate) trait ReplyApi {
    /// Identify the dedicated posting account.
    async fn identity(&self) -> Result<String, Failure>;
    /// Report a missing or mismatched target.
    async fn target(&self, reference: &Reference)
    -> Result<(Comment, Option<SystemTime>), Failure>;
    /// List the discussion, optionally restricted to recent updates for recovery.
    async fn list(
        &self,
        reference: &Reference,
        number: u64,
        listing: Listing,
    ) -> Result<Vec<ApiComment>, Failure>;
    /// Build the request without sending. Only polling the returned future
    /// may send bytes. The service marks dispatch immediately before polling.
    fn prepare_post(
        &self,
        reference: &Reference,
        target: &Comment,
        attempt: &PostAttempt<'_>,
    ) -> Result<impl Future<Output = Result<ApiComment, Failure>>, Failure>;
    /// Read the stored representation independently of the POST.
    async fn read_back(&self, reference: &Reference, id: u64) -> Result<ApiComment, Failure>;
}

/// Dispatch at most once. A preview performs only identity and target reads.
pub(crate) async fn run(
    api: &impl ReplyApi,
    input: RunInput,
    lifecycle: &str,
    stages: &impl Stages,
) -> Result<Completion, Failure> {
    let mut context = crate::reply::outcome::RecoveryContext::default();
    // Keep the failure boundary around every stage, including identity checks.
    let result = async {
        let input = &input;
        let login = stages.stage("identity_preflight", api.identity()).await?;
        if !super::valid_login(&login) {
            return Err(Failure::authentication("invalid_identity_response"));
        }
        if login.eq_ignore_ascii_case(lifecycle) {
            return Err(Failure::authentication("unexpected_owner_identity"));
        }
        let (target, observed_at) = stages
            .stage("target_read", api.target(&input.reference))
            .await?;
        if !super::core::matches_reference(&target, &input.reference) {
            return Err(Failure::target("target_mismatch"));
        }
        let author_is_reply_author = target.author.eq_ignore_ascii_case(&login);
        context.author_is_reply_author = author_is_reply_author;
        let body = compose_message(&target, &input.body, &input.tracking_id, input.options)?;
        let result = Completion {
            response_requested: super::core::should_request_response(&target, input.options.track),
            author_is_reply_author,
            target,
            reply: None,
            repository: input.reference.repository.clone(),
            tracking_id: input.tracking_id.clone(),
            deduplicated: false,
            preview: input.dry_run.then(|| body.clone()),
            posting_login: input.dry_run.then(|| login.clone()),
            reconciliation: None,
        };
        if input.dry_run {
            return Ok(result);
        }
        let intent = Intent {
            input,
            target: &result.target,
            body: &body,
            login: &login,
            observed_at,
        };
        // A supplied ID can identify an earlier attempt. A fresh random ID has no
        // earlier placement to find, so listing it would add cost without safety.
        if input.explicit_tracking_id
            && let Some(found) = intent.lookup(api, Listing::All, stages).await?
        {
            return Ok(result.verified(found, true, None));
        }
        let (stored, reconciliation) = intent.publish(api, stages, &mut context).await?;
        Ok(result.verified(stored, false, reconciliation))
    }
    .await;
    result.map_err(|failure| {
        context.tracking_id = Some(input.tracking_id);
        failure.with_context(context)
    })
}
