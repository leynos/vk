//! Orchestrate one reply and verify the remote result.

use super::{Comment, CommentKind, ComposeOptions, Failure, Reference, compose_message};
mod output;
mod publication;
use publication::Intent;
pub(crate) use publication::PostAttempt;
#[cfg(test)]
mod tests;

pub(crate) use output::ReplyResult;
use tokio::time::Instant;
use tracing::Instrument;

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
    /// Absolute operation deadline.
    pub(crate) deadline: Instant,
}

/// A comment returned by the GitHub adapter.
pub(crate) struct ApiComment {
    /// Comment returned by the API.
    pub(crate) comment: Comment,
    /// Server creation timestamp.
    pub(crate) created_at: String,
}

/// The only external operations the reply use case requires.
pub(crate) trait ReplyApi {
    /// Include every page, even when one logical read spans several requests.
    fn requests(&self) -> u32;
    /// Identify the dedicated posting account.
    async fn identity(&self) -> Result<String, Failure>;
    /// Report a missing or mismatched target.
    async fn target(&self, reference: &Reference) -> Result<Comment, Failure>;
    /// List the discussion, optionally restricted to recent updates for recovery.
    async fn list(
        &self,
        reference: &Reference,
        number: u64,
        recent: bool,
    ) -> Result<Vec<ApiComment>, Failure>;
    /// Dispatch once, with no retries or redirects.
    async fn post(
        &self,
        reference: &Reference,
        target: &Comment,
        attempt: &PostAttempt<'_>,
    ) -> Result<ApiComment, Failure>;
    /// Read the stored representation independently of the POST.
    async fn read_back(&self, reference: &Reference, id: u64) -> Result<ApiComment, Failure>;
}

/// Bound an individual stage by the original deadline. The caller knows
/// whether an interruption here means “not posted”, “unknown” or “posted”.
async fn stage<T>(
    deadline: Instant,
    name: &'static str,
    operation: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    bounded(deadline, name, operation, crate::watch::cancellation()).await?
}

/// Separate cancellation from an operation's own result so that only a
/// transport failure can trigger a reconciliation request.
async fn bounded<T>(
    deadline: Instant,
    name: &'static str,
    operation: impl Future<Output = T>,
    cancellation: impl Future<Output = ()>,
) -> Result<T, Failure> {
    let started = Instant::now();
    let result = async {
        tokio::select! {
            biased;
            () = tokio::time::sleep_until(deadline) => Err(Failure::new("timeout", "deadline_exceeded", 8)),
            () = cancellation => Err(Failure::new("interrupted", "interrupted", 130)),
            result = operation => Ok(result),
        }
    }.instrument(tracing::info_span!("reply_stage", stage = name)).await;
    metrics::histogram!("vk_reply_stage_duration_seconds", "stage" => name)
        .record(started.elapsed().as_secs_f64());
    result
}

/// Dispatch at most once. A preview performs only identity and target reads.
pub(crate) async fn run(
    api: &impl ReplyApi,
    input: RunInput,
    lifecycle: &str,
) -> Result<ReplyResult, Failure> {
    let surface = match input.reference.kind {
        CommentKind::Issue => "issue_comment",
        CommentKind::Inline => "inline_reply",
    };
    let result = execute(api, &input, lifecycle)
        .await
        .map(|mut result| {
            result.requests.rest = api.requests();
            result
        })
        .map_err(|mut failure| {
            failure.tracking_id = Some(input.tracking_id);
            failure
        });
    let outcome = match &result {
        Ok(result) if result.deduplicated => "deduplicated",
        Ok(result) if result.message.is_some() => "preview",
        Ok(_) => "posted",
        Err(error) => error.class,
    };
    metrics::counter!("vk_reply_attempts_total", "surface" => surface, "outcome" => outcome)
        .increment(1);
    tracing::info!(surface, outcome, "reply finished");
    result
}

/// Establish identity before any target read, then compose before checking placement.
async fn execute(
    api: &impl ReplyApi,
    input: &RunInput,
    lifecycle: &str,
) -> Result<ReplyResult, Failure> {
    let login = stage(input.deadline, "identity_preflight", api.identity()).await?;
    if !super::valid_login(&login) {
        return Err(Failure::authentication("invalid_identity_response"));
    }
    if login.eq_ignore_ascii_case(lifecycle) {
        return Err(Failure::authentication("unexpected_owner_identity"));
    }
    let target = stage(input.deadline, "target_read", api.target(&input.reference)).await?;
    if !super::core::matches_reference(&target, &input.reference) {
        return Err(Failure::target("target_mismatch"));
    }
    let body = compose_message(&target, &input.body, &input.tracking_id, input.options)?;
    let result = ReplyResult::composed(input, &target, &login, &body);
    if input.dry_run {
        return Ok(result);
    }
    let intent = Intent {
        input,
        target: &target,
        body: &body,
        login: &login,
    };
    if input.explicit_tracking_id
        && let Some(found) = intent.lookup(api, false, None).await?
    {
        return Ok(result.verified(found, true));
    }
    let stored = intent.publish(api).await?;
    Ok(result.verified(stored, false))
}
