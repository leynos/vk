//! Decode GitHub comments and validate their ownership.

use super::super::{Comment, CommentKind, Failure, Reference};
use crate::identifiers::{CommentId, ResourceNumber};
use serde_json::Value;

/// Convert GitHub fields into validated reply data.
pub(super) fn parse_comment(value: &Value, reference: &Reference) -> Result<Comment, Failure> {
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .and_then(CommentId::parse)
        .ok_or_else(|| Failure::target("target_unavailable"))?;
    let url =
        string_field(value, "html_url").ok_or_else(|| Failure::target("unexpected_target_url"))?;
    let number = owner_number(value, reference)?;
    let permalink = super::super::parse_reference(&url, None.into())
        .map_err(|_| Failure::target("unexpected_target_url"))?;
    let same_owner = permalink
        .repository
        .eq_ignore_ascii_case(&reference.repository)
        && permalink.number == Some(number);
    let same_comment = permalink.kind == reference.kind && permalink.comment_id == id;
    if !same_owner || !same_comment {
        return Err(Failure::target("unexpected_target_url"));
    }
    let user = value
        .get("user")
        .ok_or_else(|| Failure::target("target_author_unmentionable"))?;
    let root_id = parse_root_id(value)?;
    let author = super::super::core::Login::parse_author(user.get("login").and_then(Value::as_str));
    let author_type = author_kind(
        author.as_str().unwrap_or_default(),
        user.get("type").and_then(Value::as_str).unwrap_or_default(),
    );
    Ok(Comment {
        id,
        number,
        url,
        author,
        author_id: user.get("id").and_then(Value::as_u64),
        author_type,
        kind: reference.kind,
        root_id,
        body: string_field(value, "body").unwrap_or_default(),
    })
}

/// Verify the API owner URL against the repository and comment family.
fn owner_number(value: &Value, reference: &Reference) -> Result<ResourceNumber, Failure> {
    let owner_url = if reference.kind == CommentKind::Issue {
        "issue_url"
    } else {
        "pull_request_url"
    };
    let owner = value
        .get(owner_url)
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::target("target_mismatch"))?;
    let owner = url::Url::parse(owner).map_err(|_| Failure::target("target_mismatch"))?;
    if !is_github_api_url(&owner) {
        return Err(Failure::target("target_mismatch"));
    }
    let expected = if reference.kind == CommentKind::Issue {
        "issues"
    } else {
        "pulls"
    };
    let path = owner
        .path_segments()
        .ok_or_else(|| Failure::target("target_mismatch"))?
        .collect::<Vec<_>>();
    let ["repos", repo_owner, repo_name, resource, number_text] = path.as_slice() else {
        return Err(Failure::target("target_mismatch"));
    };
    let owner_matches = crate::repo_slug::RepoSlug::new(*repo_owner, *repo_name)
        .is_some_and(|repo| repo.eq_ignore_ascii_case(&reference.repository));
    if *resource != expected || !owner_matches {
        return Err(Failure::target("target_mismatch"));
    }
    number_text
        .parse::<u64>()
        .ok()
        .and_then(ResourceNumber::parse)
        .ok_or_else(|| Failure::target("target_mismatch"))
}

/// Reject owner URLs outside GitHub's canonical API origin.
fn is_github_api_url(owner: &url::Url) -> bool {
    owner.scheme() == "https"
        && owner.host_str() == Some("api.github.com")
        && owner.port().is_none()
        && owner.username().is_empty()
        && owner.password().is_none()
        && owner.query().is_none()
        && owner.fragment().is_none()
}

/// Read a positive root identifier when the comment is a nested reply.
fn parse_root_id(value: &Value) -> Result<Option<CommentId>, Failure> {
    Ok(match value.get("in_reply_to_id") {
        None | Some(Value::Null) => None,
        Some(raw) => Some(
            raw.as_u64()
                .and_then(CommentId::parse)
                .ok_or_else(|| Failure::target("target_mismatch"))?,
        ),
    })
}

/// Read an optional JSON string without panicking.
pub(super) fn string_field(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(str::to_owned)
}

/// Require a usable server timestamp for response searches and result framing.
pub(super) fn created_at(value: &Value) -> Result<String, Failure> {
    let timestamp = string_field(value, "created_at")
        .ok_or_else(|| Failure::new("upstream_unavailable", "invalid_created_at"))?;
    chrono::DateTime::parse_from_rfc3339(&timestamp)
        .map_err(|_| Failure::new("upstream_unavailable", "invalid_created_at"))?;
    Ok(timestamp)
}

/// A bot suffix can establish automation but cannot prove mentionability.
pub(crate) fn author_kind(login: &str, account_type: &str) -> crate::reply::core::AuthorKind {
    use crate::reply::core::AuthorKind;
    let bot = account_type == "Bot" || login.ends_with("[bot]");
    let supported = matches!(account_type, "User" | "Bot") && !login.is_empty() && login != "ghost";
    match (supported, bot) {
        (true, true) => AuthorKind::Bot,
        (true, false) => AuthorKind::User,
        (false, false) => AuthorKind::Unmentionable,
        (false, true) => AuthorKind::UnmentionableBot,
    }
}

#[cfg(test)]
mod tests {
    //! GitHub response validation needed for safe composition and correlation.

    use super::{created_at, parse_comment};
    use crate::reply::core::Login;
    use crate::reply::parse_reference;
    use rstest::rstest;
    use serde_json::{Value, json};

    #[rstest]
    #[case(json!({}), false)]
    #[case(json!({"created_at": ""}), false)]
    #[case(json!({"created_at": "tomorrow"}), false)]
    #[case(json!({"created_at": "2026-12-12T10:11:12Z"}), true)]
    fn requires_parseable_server_timestamp(#[case] value: Value, #[case] accepted: bool) {
        assert_eq!(
            created_at(&value).is_ok(),
            accepted,
            "a verified reply needs a usable GitHub creation time"
        );
    }

    #[rstest]
    #[case::omitted(json!({ "type": "User" }))]
    #[case::null(json!({ "login": null, "type": "User" }))]
    #[case::invalid(json!({ "login": "bad login", "type": "User" }))]
    fn missing_or_invalid_author_is_explicit(#[case] user: Value) {
        let reference = parse_reference(
            "https://github.com/mona-cat_octo/tool/pull/12#issuecomment-42",
            None.into(),
        )
        .expect("managed-user repository is valid");
        let reply = json!({
            "id": 42,
            "html_url": "https://github.com/mona-cat_octo/tool/pull/12#issuecomment-42",
            "issue_url": "https://api.github.com/repos/mona-cat_octo/tool/issues/12",
            "user": user
        });
        let comment = parse_comment(&reply, &reference).expect("matching comment decodes");
        assert_eq!(
            comment.author,
            Login::parse_author(None),
            "unusable author must remain explicit"
        );
        assert_eq!(
            comment.author_type,
            crate::reply::core::AuthorKind::Unmentionable,
            "a missing user login must not be classified as a mentionable user"
        );
    }
}
