//! Validated references passed to the reply use case.
//!
//! The inbound adapter owns URL syntax and repository validation. Consumers
//! receive only the typed location of a single comment.

mod inbound;
pub(crate) use inbound::parse_reference;

/// GitHub comment family selected by its URL fragment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommentKind {
    /// Conversation comment on an issue or pull request.
    Issue,
    /// Review comment attached to a pull request diff.
    Inline,
}

/// The validated location of one existing GitHub comment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Reference {
    /// Repository owner and name.
    pub(crate) repository: String,
    /// Owning issue or pull request number.
    pub(crate) number: Option<u64>,
    /// GitHub comment identifier.
    pub(crate) comment_id: u64,
    /// Comment or document type.
    pub(crate) kind: CommentKind,
}
