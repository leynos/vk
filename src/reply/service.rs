//! Orchestrate one reply and verify the remote result.

use super::{Comment, CommentKind, ComposeOptions, Failure, Reference, compose_message};
mod publication;
use publication::Intent;
pub(crate) use publication::PostAttempt;
#[cfg(test)]
mod tests;

use super::runtime::{self, Cancel, Instant};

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
}

impl Completion {
    /// Attach the stored comment after read-back or duplicate verification.
    fn verified(mut self, stored: ApiComment, deduplicated: bool) -> Self {
        self.reply = Some(stored);
        self.deduplicated = deduplicated;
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

/// Scope of a complete discussion listing.
#[derive(Clone, Copy)]
pub(crate) enum Listing<'a> {
    /// Search every page before deciding a tracking identifier is absent.
    All,
    /// Search since the target response's server Date minus sixty seconds.
    Recent(&'a str),
}

/// The only external operations the reply use case requires.
pub(crate) trait ReplyApi {
    /// Identify the dedicated posting account.
    async fn identity(&self) -> Result<String, Failure>;
    /// Report a missing or mismatched target.
    async fn target(&self, reference: &Reference) -> Result<(Comment, Option<String>), Failure>;
    /// List the discussion, optionally restricted to recent updates for recovery.
    async fn list(
        &self,
        reference: &Reference,
        number: u64,
        listing: Listing<'_>,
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

/// Dispatch at most once. A preview performs only identity and target reads.
pub(crate) async fn run(
    api: &impl ReplyApi,
    input: RunInput,
    lifecycle: &str,
    cancel: &Cancel,
) -> Result<Completion, Failure> {
    let surface = match input.reference.kind {
        CommentKind::Issue => "issue_comment",
        CommentKind::Inline => "inline_reply",
    };
    let result = execute(api, &input, lifecycle, cancel)
        .await
        .map_err(|mut failure| {
            failure.tracking_id = Some(input.tracking_id);
            failure
        });
    let outcome = match &result {
        Ok(result) if result.deduplicated => "deduplicated",
        Ok(result) if result.preview.is_some() => "preview",
        Ok(_) => "posted",
        Err(error) => error.class,
    };
    runtime::record_attempt(surface, outcome);
    result
}

/// Establish identity before any target read, then compose before checking placement.
async fn execute(
    api: &impl ReplyApi,
    input: &RunInput,
    lifecycle: &str,
    cancel: &Cancel,
) -> Result<Completion, Failure> {
    let login =
        runtime::stage(input.deadline, "identity_preflight", api.identity(), cancel).await?;
    if !super::valid_login(&login) {
        return Err(Failure::authentication("invalid_identity_response"));
    }
    if login.eq_ignore_ascii_case(lifecycle) {
        return Err(Failure::authentication("unexpected_owner_identity"));
    }
    let (target, server_date) = runtime::stage(
        input.deadline,
        "target_read",
        api.target(&input.reference),
        cancel,
    )
    .await?;
    if !super::core::matches_reference(&target, &input.reference) {
        return Err(Failure::target("target_mismatch"));
    }
    if target.author.eq_ignore_ascii_case(&login) {
        runtime::warn_same_author();
    }
    let body = compose_message(&target, &input.body, &input.tracking_id, input.options)?;
    let result = Completion {
        response_requested: super::core::should_request_response(&target, input.options.track),
        author_is_reply_author: target.author.eq_ignore_ascii_case(&login),
        target,
        reply: None,
        repository: input.reference.repository.clone(),
        tracking_id: input.tracking_id.clone(),
        deduplicated: false,
        preview: input.dry_run.then(|| body.clone()),
    };
    if input.dry_run {
        return Ok(result);
    }
    let intent = Intent {
        input,
        target: &result.target,
        body: &body,
        login: &login,
        server_date: server_date.as_deref(),
    };
    // A supplied ID can identify an earlier attempt. A fresh random ID has no
    // earlier placement to find, so listing it would add cost without safety.
    if input.explicit_tracking_id
        && let Some(found) = intent.lookup(api, Listing::All, cancel).await?
    {
        return Ok(result.verified(found, true));
    }
    let stored = intent.publish(api, cancel).await?;
    Ok(result.verified(stored, false))
}
