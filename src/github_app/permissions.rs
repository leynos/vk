//! Repository permission requests for App installation tokens.
//!
//! A [`TokenScope`](crate::github_app::auth::TokenScope) pairs one repository
//! with a list of permissions, each carrying its own access level. Watch
//! scopes stay read-only; the one-shot commands request only what their own
//! operation needs.

use std::fmt;

/// The access an installation token needs for one repository permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// Read-only access.
    Read,
    /// Read and write access.
    Write,
}

impl Access {
    /// The value GitHub expects in a token request.
    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

impl fmt::Display for Access {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One repository permission requested for an installation token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Permission {
    /// GitHub permission name, such as `pull_requests`.
    pub(crate) name: &'static str,
    /// Access level requested for it.
    pub(crate) access: Access,
}

impl Permission {
    /// A read-only permission.
    #[must_use]
    pub(crate) const fn read(name: &'static str) -> Self {
        Self {
            name,
            access: Access::Read,
        }
    }

    /// A read-write permission.
    #[must_use]
    pub(crate) const fn write(name: &'static str) -> Self {
        Self {
            name,
            access: Access::Write,
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.name, self.access)
    }
}

/// Render requested permissions for a diagnostic message.
#[must_use]
pub(crate) fn describe(permissions: &[Permission]) -> String {
    permissions
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Repository permissions requested for a pull request watch, all read-only.
/// Contents is what lets the token see the head commit, and with it the
/// checks, of a private repository.
pub(crate) const PULL_REQUEST_PERMISSIONS: &[Permission] = &[
    Permission::read("metadata"),
    Permission::read("contents"),
    Permission::read("pull_requests"),
    Permission::read("checks"),
    Permission::read("statuses"),
];

/// Repository permissions requested to watch a pull request's required
/// checks, all read-only. Classic branch protection can be read only with
/// the Administration permission.
pub(crate) const REQUIRED_CHECKS_PERMISSIONS: &[Permission] = &[
    Permission::read("metadata"),
    Permission::read("contents"),
    Permission::read("pull_requests"),
    Permission::read("checks"),
    Permission::read("statuses"),
    Permission::read("administration"),
];

/// Repository permissions requested for a workflow run watch, all read-only.
pub(crate) const RUN_PERMISSIONS: &[Permission] =
    &[Permission::read("metadata"), Permission::read("actions")];

/// Repository permissions needed by `vk pr`, including branch lookup.
pub(crate) const PR_COMMAND_PERMISSIONS: &[Permission] = &[
    Permission::read("metadata"),
    Permission::read("pull_requests"),
];

/// Repository permissions needed by `vk issue`.
pub(crate) const ISSUE_COMMAND_PERMISSIONS: &[Permission] =
    &[Permission::read("metadata"), Permission::read("issues")];

/// Repository permissions needed by `vk resolve`.
pub(crate) const RESOLVE_COMMAND_PERMISSIONS: &[Permission] = &[
    Permission::read("metadata"),
    Permission::read("pull_requests"),
    Permission::write("contents"),
];
