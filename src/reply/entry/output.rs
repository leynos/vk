//! Stable output documents constructed from successful domain completions.

use crate::reply::{CommentKind, service::Completion};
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
    /// Verified posting login for previews.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) posting_login: Option<String>,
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
    /// Render verified domain facts into the stable machine document.
    pub(crate) fn from_completion(completion: Completion, requests: u32) -> Self {
        let Completion {
            target,
            reply,
            repository,
            tracking_id,
            response_requested,
            author_is_reply_author,
            deduplicated,
            preview,
            posting_login,
            reconciliation: _,
        } = completion;
        let is_inline = target.kind == CommentKind::Inline;
        let is_preview = preview.is_some();
        let is_verified = reply.is_some();
        let author_is_bot = target.is_bot();
        let root_comment_id = is_inline.then(|| target.root_id().to_string());
        Self {
            schema_version: "1",
            kind: if is_preview {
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
                url: target.url,
                comment_id: target.id.to_string(),
                repository,
                number: target.number.get(),
                author: target.author.into_display(),
                author_id: target.author_id.map(|id| id.to_string()),
                author_is_bot,
                author_is_reply_author,
                root_comment_id,
            },
            reply: reply.map(|stored| {
                let comment = stored.comment;
                PostedResult {
                    url: comment.url,
                    comment_id: comment.id.to_string(),
                    created_at: stored.created_at,
                    author: comment.author.into_display(),
                    in_reply_to_id: comment.root_id.map(|id| id.to_string()),
                }
            }),
            tracking: TrackingResult {
                id: tracking_id,
                response_requested,
                placement: if response_requested {
                    "trailer"
                } else {
                    "marker"
                },
            },
            posting_login,
            deduplicated,
            verified: is_verified,
            requests: RequestCount { rest: requests },
            exit_code: 0,
            message: preview,
        }
    }
}
