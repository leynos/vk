//! Stable result documents constructed only from validated comment metadata.

use super::{ApiComment, Comment, CommentKind, RunInput};
use serde::Serialize;

/// Machine result for a verified reply or preview.
#[derive(Serialize)]
pub(crate) struct ReplyResult {
    /// Machine output schema revision.
    pub(crate) schema_version: &'static str,
    /// Comment or document type.
    pub(crate) kind: &'static str,
    /// Referenced comment metadata.
    pub(crate) target: TargetResult,
    /// Posted comment metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reply: Option<PostedResult>,
    /// Correlation metadata.
    pub(crate) tracking: TrackingResult,
    /// Whether an existing matching reply was found.
    pub(crate) deduplicated: bool,
    /// Whether read-back matched the write.
    pub(crate) verified: bool,
    /// Count of REST requests made.
    pub(crate) requests: RequestCount,
    /// Process status code.
    pub(crate) exit_code: u8,
    /// Safe diagnostic or preview message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
}

/// Target comment fields used to locate a response.
#[derive(Serialize)]
pub(crate) struct TargetResult {
    /// Comment or document type.
    pub(crate) kind: &'static str,
    /// Canonical public comment URL.
    pub(crate) url: String,
    /// GitHub comment identifier.
    pub(crate) comment_id: String,
    /// Repository owner and name.
    pub(crate) repository: String,
    /// Owning issue or pull request number.
    pub(crate) number: u64,
    /// Comment author login.
    pub(crate) author: String,
    /// Stable GitHub author identifier.
    pub(crate) author_id: Option<String>,
    /// Whether GitHub classified the author as a bot.
    pub(crate) author_is_bot: bool,
    /// Whether the target and posting identity match.
    pub(crate) author_is_reply_author: bool,
    /// Root of the review thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) root_comment_id: Option<String>,
}

/// Verified posted comment fields.
#[derive(Serialize)]
pub(crate) struct PostedResult {
    /// Canonical public comment URL.
    pub(crate) url: String,
    /// GitHub comment identifier.
    pub(crate) comment_id: String,
    /// Server creation timestamp.
    pub(crate) created_at: String,
    /// Comment author login.
    pub(crate) author: String,
    /// Root comment identifier of an inline reply.
    pub(crate) in_reply_to_id: Option<String>,
}

/// Correlation fields emitted for every composed reply.
#[derive(Serialize)]
pub(crate) struct TrackingResult {
    /// Correlation identifier.
    pub(crate) id: String,
    /// Whether the trailer asks for a quotation.
    pub(crate) response_requested: bool,
    /// Visible trailer or hidden marker.
    pub(crate) placement: &'static str,
}

/// Number of REST requests completed in this invocation.
#[derive(Serialize)]
pub(crate) struct RequestCount {
    /// REST requests made by this invocation.
    pub(crate) rest: u32,
}

impl ReplyResult {
    /// Start with a preview or pending result, before attaching a verified reply.
    pub(super) fn composed(input: &RunInput, target: &Comment, login: &str, body: &str) -> Self {
        let is_inline = target.kind == CommentKind::Inline;
        let response_requested =
            super::super::core::should_request_response(target, input.options.track);
        let author_is_reply_author = target.author.eq_ignore_ascii_case(login);
        if author_is_reply_author {
            tracing::warn!("the target was written by the posting account");
        }
        Self {
            schema_version: "1",
            kind: if input.dry_run {
                "vk.reply.preview"
            } else {
                "vk.reply.result"
            },
            target: TargetResult {
                kind: if is_inline {
                    "review_comment"
                } else {
                    "issue_comment"
                },
                url: target.url.clone(),
                comment_id: target.id.to_string(),
                repository: input.reference.repository.clone(),
                number: target.number,
                author: target.author.clone(),
                author_id: target.author_id.map(|id| id.to_string()),
                author_is_bot: target.is_bot(),
                author_is_reply_author,
                root_comment_id: is_inline.then(|| target.root_id().to_string()),
            },
            reply: None,
            tracking: TrackingResult {
                id: input.tracking_id.clone(),
                response_requested,
                placement: if response_requested {
                    "trailer"
                } else {
                    "marker"
                },
            },
            deduplicated: false,
            verified: false,
            requests: RequestCount { rest: 0 },
            exit_code: 0,
            message: input.dry_run.then(|| body.to_owned()),
        }
    }

    /// Keep public attribution from the stored comment, including an earlier exact match.
    pub(super) fn verified(mut self, stored: ApiComment, deduplicated: bool) -> Self {
        let comment = stored.comment;
        self.reply = Some(PostedResult {
            url: comment.url,
            comment_id: comment.id.to_string(),
            created_at: stored.created_at,
            author: comment.author,
            in_reply_to_id: comment.root_id.map(|id| id.to_string()),
        });
        self.verified = true;
        self.deduplicated = deduplicated;
        self
    }
}
