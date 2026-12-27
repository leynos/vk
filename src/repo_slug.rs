//! Validated GitHub repository identity shared by command adapters.

use std::fmt;
use std::ops::Deref;

use crate::repo_segment::is_valid_segment;

/// Read-only owner and repository components.
///
/// `RepoSlug` dereferences to these parts so existing readers can access
/// `owner` and `name` without gaining a way to mutate a validated slug.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoParts {
    /// Repository owner or organization.
    pub owner: String,
    /// Repository name.
    pub name: String,
}

/// One path-safe `owner/name` pair accepted by GitHub adapters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoSlug(RepoParts);

impl RepoSlug {
    /// Validate owner and name without changing their spelling.
    ///
    /// For example, `new("mona-cat_octo", "tool")` succeeds, while an owner
    /// containing `?` fails before a URL can be formed.
    pub fn new(owner: impl Into<String>, name: impl Into<String>) -> Option<Self> {
        let parts = RepoParts {
            owner: owner.into(),
            name: name.into(),
        };
        (is_valid_segment(&parts.owner) && is_valid_segment(&parts.name)).then_some(Self(parts))
    }

    /// Parse exactly one slash-delimited repository identity.
    ///
    /// For example, `parse("owner/tool")` succeeds and
    /// `parse("owner/tool/extra")` fails.
    pub fn parse(input: &str) -> Option<Self> {
        let (owner, name) = input.split_once('/')?;
        Self::new(owner, name)
    }

    /// Compare owner and name without depending on GitHub's display case.
    ///
    /// For example, `Owner/Tool` and `owner/tool` compare equal.
    pub(crate) fn eq_ignore_ascii_case(&self, other: &Self) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.name.eq_ignore_ascii_case(&other.name)
    }
}

impl Deref for RepoSlug {
    type Target = RepoParts;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Display for RepoSlug {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.owner, self.name)
    }
}

#[cfg(test)]
mod tests {
    //! Boundary examples for repository owner and name validation.

    use super::RepoSlug;
    use rstest::rstest;

    #[rstest]
    #[case::ordinary("leynos", "vk", true)]
    #[case::managed_user("mona-cat_octo", "project", true)]
    #[case::owner_dot("acme.tools", "project", true)]
    #[case::repo_punctuation("acme", "tool_1.2", true)]
    #[case::empty_owner("", "tool", false)]
    #[case::parent_owner("..", "tool", false)]
    #[case::query_owner("owner?x", "tool", false)]
    #[case::slash_name("owner", "tool/other", false)]
    #[case::empty_name("owner", "", false)]
    #[case::parent_name("owner", "..", false)]
    fn validates_repository_parts(#[case] owner: &str, #[case] name: &str, #[case] is_valid: bool) {
        assert_eq!(
            RepoSlug::new(owner, name).is_some(),
            is_valid,
            "unexpected validation for {owner:?}/{name:?}"
        );
    }

    #[rstest]
    #[case("owner/repo", true)]
    #[case("mona-cat_octo/repo", true)]
    #[case("owner/repo/extra", false)]
    #[case("owner?x/repo", false)]
    fn parses_one_pair(#[case] input: &str, #[case] is_valid: bool) {
        assert_eq!(
            RepoSlug::parse(input).is_some(),
            is_valid,
            "unexpected repository slug parse for {input:?}"
        );
    }
}
