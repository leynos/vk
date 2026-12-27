//! Validate and compose replies without depending on GitHub transport.

use super::{CommentKind, Failure, Reference};
use crate::identifiers::{CommentId, ResourceNumber};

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

/// A comment author login validated at the GitHub response boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Login(LoginValue);

/// A missing author remains distinct from a valid, non-empty login.
#[derive(Clone, Debug, PartialEq, Eq)]
enum LoginValue {
    /// GitHub supplied a safe login spelling.
    Known(String),
    /// GitHub omitted the author or supplied an unusable spelling.
    Missing,
}

impl Login {
    /// Validate an optional comment author, retaining the bot suffix for display.
    ///
    /// For example, `mona[bot]` is retained and a missing field is explicit.
    pub(crate) fn parse_author(value: Option<&str>) -> Self {
        match value {
            Some(login)
                if valid_login(login) || login.strip_suffix("[bot]").is_some_and(valid_login) =>
            {
                Self(LoginValue::Known(login.to_owned()))
            }
            _ => Self(LoginValue::Missing),
        }
    }

    /// Validate the posting account's login without accepting display suffixes.
    ///
    /// For example, `writer` succeeds while `writer[bot]` is unavailable.
    pub(crate) fn parse_identity(value: Option<&str>) -> Self {
        match value {
            Some(login) if valid_login(login) => Self(LoginValue::Known(login.to_owned())),
            _ => Self(LoginValue::Missing),
        }
    }

    /// Borrow a validated login when GitHub supplied one.
    ///
    /// For example, a missing login yields `None` instead of an empty string.
    pub(crate) fn as_str(&self) -> Option<&str> {
        match &self.0 {
            LoginValue::Known(value) => Some(value),
            LoginValue::Missing => None,
        }
    }

    /// Compare a present login with the posting identity.
    ///
    /// For example, `Writer` matches `writer`; a missing login matches none.
    pub(crate) fn eq_ignore_ascii_case(&self, other: &str) -> bool {
        self.as_str()
            .is_some_and(|login| login.eq_ignore_ascii_case(other))
    }

    /// Preserve the existing empty-author presentation for missing users.
    ///
    /// For example, a missing author yields an empty display field.
    pub(crate) fn into_display(self) -> String {
        match self.0 {
            LoginValue::Known(value) => value,
            LoginValue::Missing => String::new(),
        }
    }
}

#[cfg(test)]
impl From<&str> for Login {
    fn from(value: &str) -> Self {
        Self::parse_author(Some(value))
    }
}

#[cfg(test)]
impl From<String> for Login {
    fn from(value: String) -> Self {
        Self::parse_author(Some(&value))
    }
}

/// Resolved target comment fields needed to compose and verify a reply.
#[derive(Clone, Debug)]
pub(crate) struct Comment {
    /// Correlation identifier.
    pub(crate) id: CommentId,
    /// Owning issue or pull request number.
    pub(crate) number: ResourceNumber,
    /// Canonical public comment URL.
    pub(crate) url: String,
    /// Comment author login.
    pub(crate) author: Login,
    /// Stable GitHub author identifier.
    pub(crate) author_id: Option<u64>,
    /// Capabilities for mentions and correlation.
    pub(crate) author_type: AuthorKind,
    /// Comment or document type.
    pub(crate) kind: CommentKind,
    /// Parent review comment identifier when this is a nested reply.
    pub(crate) root_id: Option<CommentId>,
    /// Normalized caller message.
    pub(crate) body: String,
}

impl Comment {
    /// Return the first comment in this review thread.
    pub(crate) fn root_id(&self) -> CommentId {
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
    let normalized = body.replace("\r\n", "\n");
    let trimmed = normalized.trim_end();
    if is_invalid_body(body, trimmed) {
        return Err(Failure::usage("invalid_body"));
    }
    Ok(trimmed.into())
}

/// Check the finite body rejection rules before a credential is read.
fn is_invalid_body(original: &str, normalized: &str) -> bool {
    original.len() > 60_000
        || original.contains('\0')
        || normalized.trim().is_empty()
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
    let raw_login = comment
        .author
        .as_str()
        .ok_or_else(|| Failure::target("target_author_unmentionable"))?;
    let login = raw_login.strip_suffix("[bot]").unwrap_or(raw_login);
    if !is_mentionable(comment, login) {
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

/// Check author capabilities and safe mention spelling together.
fn is_mentionable(comment: &Comment, login: &str) -> bool {
    matches!(comment.author_type, AuthorKind::User | AuthorKind::Bot) && valid_login(login)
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
