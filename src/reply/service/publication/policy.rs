//! Select correctly placed replies without trusting copied identifiers.

use super::{ApiComment, Comment, CommentKind, Failure, Intent, Listing, ReplyApi, Stages};
use crate::reply::outcome::{FailureClass, WriteState};

impl Intent<'_> {
    /// A matching body in a different review thread cannot discharge this request.
    pub(super) fn matches(&self, comment: &Comment) -> bool {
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
    pub(in crate::reply::service) async fn lookup(
        &self,
        api: &impl ReplyApi,
        listing: Listing,
        stages: &impl Stages,
    ) -> Result<Option<ApiComment>, Failure> {
        let required_writer = match listing {
            Listing::All => None,
            Listing::Recent(_) => Some(self.login),
        };
        let stage = match listing {
            Listing::All => "duplicate_check",
            Listing::Recent(_) => "reconciliation",
        };
        let operation = api.list(&self.input.reference, self.target.number, listing);
        let comments = stages
            .stage(stage, operation)
            .await
            .map_err(|error| match error.class {
                FailureClass::Authentication
                | FailureClass::RateLimited
                | FailureClass::Timeout
                | FailureClass::Interrupted => error,
                FailureClass::Usage
                | FailureClass::Failed
                | FailureClass::TargetUnavailable
                | FailureClass::OutcomeUnverified
                | FailureClass::UpstreamUnavailable => {
                    Failure::unverified("duplicate_check_incomplete", WriteState::NotPosted)
                }
            })?;
        self.select(comments, required_writer)
    }

    /// Select a correctly placed original ahead of echoes and copied text.
    pub(super) fn select(
        &self,
        comments: Vec<ApiComment>,
        required_writer: Option<&str>,
    ) -> Result<Option<ApiComment>, Failure> {
        let mut conflict = false;
        for candidate in comments {
            if self.matches(&candidate.comment)
                && required_writer
                    .is_none_or(|login| candidate.comment.author.eq_ignore_ascii_case(login))
            {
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
}
