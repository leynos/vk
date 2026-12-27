//! Single dispatch, placement policy and independent read-back verification.

use super::{
    ApiComment, Comment, CommentKind, Failure, Listing, ReplyApi, RunInput, Stages, recent_since,
};
use std::time::SystemTime;
mod attempt;
mod policy;
mod recovery;
pub(crate) use attempt::PostAttempt;
#[cfg(test)]
use attempt::PostPhase;
use attempt::post_stage;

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
    /// Neutral target observation time, needed only after an ambiguous write.
    pub(super) observed_at: Option<SystemTime>,
}

#[cfg(test)]
mod tests;
