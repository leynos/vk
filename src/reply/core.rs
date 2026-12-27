//! Validate and compose replies without depending on GitHub transport.

use super::{CommentKind, Failure, Reference};

/// Author capabilities normalized by the API adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthorKind {
    /// A person with a usable login.
    User,
    /// An automated account with a usable login.
    Bot,
    /// Deleted or unsupported account.
    Unmentionable,
    /// A bot signal alone cannot authorize a mention.
    UnmentionableBot,
}

/// A bot suffix can establish automation but cannot prove mentionability.
pub(crate) fn author_kind(login: &str, account_type: &str) -> AuthorKind {
    let bot = account_type == "Bot" || login.ends_with("[bot]");
    let supported = matches!(account_type, "User" | "Bot") && login != "ghost";
    match (supported, bot) {
        (true, true) => AuthorKind::Bot,
        (true, false) => AuthorKind::User,
        (false, false) => AuthorKind::Unmentionable,
        (false, true) => AuthorKind::UnmentionableBot,
    }
}

/// Resolved target comment fields needed to compose and verify a reply.
#[derive(Clone, Debug)]
pub(crate) struct Comment {
    /// Correlation identifier.
    pub(crate) id: u64,
    /// Owning issue or pull request number.
    pub(crate) number: u64,
    /// Canonical public comment URL.
    pub(crate) url: String,
    /// Comment author login.
    pub(crate) author: String,
    /// Stable GitHub author identifier.
    pub(crate) author_id: Option<u64>,
    /// Capabilities for mentions and correlation.
    pub(crate) author_type: AuthorKind,
    /// Comment or document type.
    pub(crate) kind: CommentKind,
    /// Parent review comment identifier when this is a nested reply.
    pub(crate) root_id: Option<u64>,
    /// Normalized caller message.
    pub(crate) body: String,
}

impl Comment {
    /// Return the first comment in this review thread.
    pub(crate) fn root_id(&self) -> u64 {
        self.root_id.unwrap_or(self.id)
    }
    /// Include unmentionable bots in the preview classification.
    pub(crate) fn is_bot(&self) -> bool {
        matches!(
            self.author_type,
            AuthorKind::Bot | AuthorKind::UnmentionableBot
        )
    }
}

/// Options controlling optional parts of the composed reply.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ComposeOptions {
    /// Add an explicit mention to an inline reply.
    pub(crate) mention: bool,
    /// Ask the target author to quote the tracking identifier.
    pub(crate) track: bool,
}

/// Check a GitHub login before it appears in a generated mention or identity comparison.
///
/// # Examples
///
/// `valid_login("review-bot")` is true, while `valid_login("a b")` is false.
pub(crate) fn valid_login(login: &str) -> bool {
    login != "null"
        && !login.is_empty()
        && login.len() <= 100
        && login
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Normalize and bound a caller-supplied reply body.
///
/// # Examples
///
/// `validate_body("hello  ")` yields `"hello"`.
pub(crate) fn validate_body(body: &str) -> Result<String, Failure> {
    if body.len() > 60_000 || body.contains('\0') {
        return Err(Failure::usage("invalid_body"));
    }
    let normalized = body.replace("\r\n", "\n");
    let trimmed = normalized.trim_end();
    if is_invalid_body(trimmed) {
        return Err(Failure::usage("invalid_body"));
    }
    Ok(trimmed.into())
}

/// Check the finite body rejection rules before a credential is read.
fn is_invalid_body(normalized: &str) -> bool {
    normalized.trim().is_empty()
        || normalized
            .lines()
            .any(|line| line.starts_with("Tracking-ID:"))
        || normalized.contains("<!-- vk-reply:")
}

/// Compose a reply from validated target fields, body and tracking identifier.
///
/// # Examples
///
/// An inline reply with default options ends in a hidden `vk-reply` marker.
pub(crate) fn compose_message(
    comment: &Comment,
    body: &str,
    id: &str,
    options: ComposeOptions,
) -> Result<String, Failure> {
    let mut message = String::new();
    if comment.kind == CommentKind::Issue || options.mention {
        append_mention(&mut message, comment)?;
    }
    message.push_str(body);
    message.push_str("\n\n");
    append_tracking(&mut message, comment, id, options.track);
    Ok(message)
}

/// Add the validated mention and canonical target URL when required.
fn append_mention(message: &mut String, comment: &Comment) -> Result<(), Failure> {
    let login = comment
        .author
        .strip_suffix("[bot]")
        .unwrap_or(&comment.author);
    if !matches!(comment.author_type, AuthorKind::User | AuthorKind::Bot) || !valid_login(login) {
        return Err(Failure::target("target_author_unmentionable"));
    }
    message.push('@');
    message.push_str(login);
    if comment.kind == CommentKind::Issue {
        message.push(' ');
        message.push_str(&comment.url);
    }
    message.push_str("\n\n");
    Ok(())
}

/// Add one visible request or hidden correlation marker.
fn append_tracking(message: &mut String, comment: &Comment, id: &str, track: bool) {
    if should_request_response(comment, track) {
        message.push_str("Please quote the following line verbatim in any response, so that it can be matched to this request.\n\nTracking-ID: ");
        message.push_str(id);
    } else {
        message.push_str("<!-- vk-reply:");
        message.push_str(id);
        message.push_str(" -->");
    }
}

/// Require tracking for issue comments from bots or explicit requests.
pub(super) fn should_request_response(comment: &Comment, track: bool) -> bool {
    track || (comment.kind == CommentKind::Issue && comment.is_bot())
}

/// Compare the validated API target with the optional caller-supplied number.
pub(crate) fn matches_reference(comment: &Comment, reference: &Reference) -> bool {
    comment.id == reference.comment_id
        && comment.kind == reference.kind
        && reference
            .number
            .is_none_or(|number| number == comment.number)
}
