//! Decode GitHub comments and validate their ownership.

use super::super::{Comment, CommentKind, Failure, Reference};
use crate::reply::outcome::FailureClass;
use serde_json::Value;

/// Convert GitHub fields into validated reply data.
pub(super) fn parse_comment(value: &Value, reference: &Reference) -> Result<Comment, Failure> {
    let id = value
        .get("id")
        .and_then(Value::as_u64)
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
    let author = string_field(user, "login").unwrap_or_default();
    let account_type = user.get("type").and_then(Value::as_str).unwrap_or_default();
    let is_bot = account_type == "Bot" || author.ends_with("[bot]");
    let is_supported = matches!(account_type, "User" | "Bot") && author != "ghost";
    let author_type = crate::reply::core::author_kind(is_supported, is_bot);
    let mention_name = author.strip_suffix("[bot]").unwrap_or(&author).to_owned();
    Ok(Comment {
        id,
        number,
        url,
        author,
        mention_name,
        author_id: user.get("id").and_then(Value::as_u64),
        author_type,
        kind: reference.kind,
        root_id,
        body: string_field(value, "body").unwrap_or_default(),
    })
}

#[cfg(test)]
mod author_tests {
    //! Check that REST account fields become explicit reply author facts.

    use super::parse_comment;
    use crate::reply::{ComposeOptions, compose_message, core::AuthorKind, parse_reference};
    use rstest::rstest;
    use serde_json::json;

    #[rstest]
    #[case("mona", "User", AuthorKind::User, "mona")]
    #[case("mona", "Bot", AuthorKind::Bot, "mona")]
    #[case("mona[bot]", "User", AuthorKind::Bot, "mona")]
    #[case("mona[bot]", "Mannequin", AuthorKind::UnmentionableBot, "mona")]
    #[case("ghost", "User", AuthorKind::Unmentionable, "ghost")]
    #[case("mona", "Organization", AuthorKind::Unmentionable, "mona")]
    fn translates_rest_author_fields(
        #[case] login: &str,
        #[case] account_type: &str,
        #[case] expected: AuthorKind,
        #[case] expected_mention: &str,
    ) {
        let reference = parse_reference(
            "https://github.com/acme/widgets/issues/123#issuecomment-4002",
            None.into(),
        )
        .expect("valid target reference");
        let value = json!({
            "id": 4002,
            "html_url": "https://github.com/acme/widgets/issues/123#issuecomment-4002",
            "issue_url": "https://api.github.com/repos/acme/widgets/issues/123",
            "user": {"login": login, "type": account_type}
        });
        let comment = parse_comment(&value, &reference).expect("valid target representation");
        assert_eq!(comment.author_type, expected, "REST author classification");
        assert_eq!(
            comment.mention_name, expected_mention,
            "normalized mention name"
        );
        assert_eq!(comment.author, login, "raw author login remains available");
        let composed =
            compose_message(&comment, "Fixed.", "tracking-id", ComposeOptions::default());
        if matches!(expected, AuthorKind::User | AuthorKind::Bot) {
            assert!(
                composed
                    .expect("mentionable author")
                    .starts_with(&format!("@{expected_mention} ")),
                "composed reply must use the normalized mention name"
            );
        } else {
            assert_eq!(
                composed.err().map(|failure| failure.code),
                Some("target_author_unmentionable"),
                "unsupported authors must be refused before posting"
            );
        }
    }
}

/// Verify the API owner URL against the repository and comment family.
pub(super) fn owner_number(value: &Value, reference: &Reference) -> Result<u64, Failure> {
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
    if *resource != expected
        || !format!("{repo_owner}/{repo_name}").eq_ignore_ascii_case(&reference.repository)
    {
        return Err(Failure::target("target_mismatch"));
    }
    number_text
        .parse()
        .map_err(|_| Failure::target("target_mismatch"))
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
fn parse_root_id(value: &Value) -> Result<Option<u64>, Failure> {
    Ok(match value.get("in_reply_to_id") {
        None | Some(Value::Null) => None,
        Some(raw) => Some(
            raw.as_u64()
                .filter(|id| *id > 0)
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
        .ok_or_else(|| Failure::new(FailureClass::UpstreamUnavailable, "invalid_created_at"))?;
    chrono::DateTime::parse_from_rfc3339(&timestamp)
        .map_err(|_| Failure::new(FailureClass::UpstreamUnavailable, "invalid_created_at"))?;
    Ok(timestamp)
}

#[cfg(test)]
mod tests {
    //! Server timestamp validation needed for response correlation.

    use super::created_at;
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
}

#[cfg(test)]
mod ownership {
    //! Vary one field of a consistent target and distinguish owner from link errors.
    use super::parse_comment;
    use crate::reply::parse_reference;
    use rstest::rstest;
    use serde_json::json;

    const LINK: &str = "https://github.com/acme/widgets/pull/123#issuecomment-4002";
    const OWNER: &str = "https://api.github.com/repos/acme/widgets/issues/123";

    #[rstest]
    #[case("html_url", "github.com", "example.net", "unexpected_target_url")]
    #[case("html_url", "4002", "4003", "unexpected_target_url")]
    #[case("html_url", "issuecomment-", "discussion_r", "unexpected_target_url")]
    #[case("html_url", "widgets", "gadgets", "unexpected_target_url")]
    #[case("html_url", "123", "124", "unexpected_target_url")]
    #[case("issue_url", "api.github.com", "example.net", "target_mismatch")]
    #[case("issue_url", "repos", "projects", "target_mismatch")]
    #[case(
        "issue_url",
        "api.github.com",
        ":secret@api.github.com",
        "target_mismatch"
    )]
    #[case("issue_url", "issues", "pulls", "target_mismatch")]
    #[case("issue_url", "widgets", "gadgets", "target_mismatch")]
    #[case("issue_url", "https:", "http:", "target_mismatch")]
    #[case("issue_url", "123", "123/extra", "target_mismatch")]
    #[case("issue_url", "123", "123/", "target_mismatch")]
    #[case("issue_url", "/123", "", "target_mismatch")]
    #[case("issue_url", "123", "oops", "target_mismatch")]
    #[case("issue_url", "acme", "other", "target_mismatch")]
    #[case("issue_url", "123", "123?query", "target_mismatch")]
    #[case("issue_url", "123", "123#anchor", "target_mismatch")]
    #[case("issue_url", "api.github.com", "api.github.com:444", "target_mismatch")]
    #[case(
        "issue_url",
        "api.github.com",
        "user@api.github.com",
        "target_mismatch"
    )]
    fn rejects_inconsistent_ownership(
        #[case] field: &str,
        #[case] from: &str,
        #[case] to: &str,
        #[case] code: &str,
    ) {
        let reference = parse_reference(LINK, None.into()).expect("valid target");
        let mut value = json!({"id":4002,"user":{"login":"mona","type":"User"},
            "html_url": LINK, "issue_url": OWNER});
        assert!(
            parse_comment(&value, &reference).is_ok(),
            "baseline must be valid"
        );
        let url = value
            .get_mut(field)
            .expect("fixture must contain the requested field");
        let original = url.as_str().expect("the ownership field must be a URL");
        assert!(
            original.contains(from),
            "missing mutation target {from} in {field}"
        );
        *url = json!(original.replace(from, to));
        let Err(error) = parse_comment(&value, &reference) else {
            panic!("accepted inconsistent {field} with {to}");
        };
        assert_eq!(error.code, code, "wrong diagnostic for {field} with {to}");
    }
}
