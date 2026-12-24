//! GitHub App installation credentials and token scopes.
//!
//! Commands authenticate as an App installation through [`TokenProvider`].
//! The local-key adapter signs a JSON Web Token (JWT) with a private key held
//! on this host and exchanges it for a short-lived installation token, limited
//! to one repository and a command-specific set of permissions. A helper that
//! keeps the key under another account could implement the same trait later.
//! No personal token is ever consulted here.

mod local_key;

use std::fmt;

use chrono::{DateTime, Utc};

use super::api::Secret;
use super::budget::DeferralReason;
use super::permissions::describe;
pub(crate) use super::permissions::{
    PULL_REQUEST_PERMISSIONS, Permission, REQUIRED_CHECKS_PERMISSIONS, RUN_PERMISSIONS,
};

pub(crate) use local_key::{LocalKeyProvider, load_signing_key};

/// A short-lived installation token and its provenance.
#[derive(Debug, Clone)]
pub(crate) struct InstallationCredential {
    /// The bearer token.
    pub(crate) token: Secret,
    /// When GitHub expires the token.
    pub(crate) expires_at: DateTime<Utc>,
    /// Installation the token belongs to.
    pub(crate) installation_id: u64,
}

/// Why an installation token could not be obtained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AuthError {
    /// The private key file could not be read.
    KeyUnreadable {
        /// Key location.
        path: String,
        /// I/O error category.
        kind: std::io::ErrorKind,
    },
    /// The private key is accessible to other users.
    KeyTooPermissive {
        /// Key location.
        path: String,
        /// Permission bits found.
        mode: u32,
    },
    /// The file is not an RSA private key in PEM form.
    KeyInvalid {
        /// Key location.
        path: String,
    },
    /// The token request could not be signed.
    Signing,
    /// GitHub rejected the App's signature or identity.
    AppRejected,
    /// The repository owner or name is not a safe path segment.
    InvalidRepository {
        /// Repository owner.
        owner: String,
        /// Repository name.
        repo: String,
    },
    /// The App is not installed on the repository.
    NotInstalled {
        /// Repository owner.
        owner: String,
        /// Repository name.
        repo: String,
    },
    /// The installation lacks a permission the operation needs.
    PermissionsUnavailable {
        /// Permissions that were requested.
        permissions: &'static [Permission],
    },
    /// GitHub could not be reached or answered with a server error.
    Unavailable,
    /// The shared request budget did not admit a request; nothing was sent.
    Deferred(DeferralReason),
    /// GitHub answered in an unexpected shape.
    Protocol,
}

impl fmt::Display for AuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyUnreadable { path, kind } => {
                write!(
                    formatter,
                    "the GitHub App private key at {path} could not be read ({kind})"
                )
            }
            Self::KeyTooPermissive { path, mode } => write!(
                formatter,
                "the GitHub App private key at {path} is accessible to other users (mode {mode:03o}); \
                 run `chmod 600` on it"
            ),
            Self::KeyInvalid { path } => {
                write!(
                    formatter,
                    "the file at {path} is not an RSA private key in PEM form"
                )
            }
            Self::Signing => formatter.write_str("the App token request could not be signed"),
            Self::AppRejected => formatter
                .write_str("GitHub rejected the App credentials; check app_id and the private key"),
            Self::InvalidRepository { owner, repo } => write!(
                formatter,
                "the repository {owner}/{repo} is not a valid GitHub repository"
            ),
            Self::NotInstalled { owner, repo } => write!(
                formatter,
                "the GitHub App is not installed on {owner}/{repo}, or the repository does not exist"
            ),
            Self::PermissionsUnavailable { permissions } => write!(
                formatter,
                "the GitHub App installation cannot grant the permissions requested: {}",
                describe(permissions)
            ),
            Self::Unavailable => formatter
                .write_str("GitHub could not be reached while obtaining an installation token"),
            Self::Deferred(reason) => write!(
                formatter,
                "a request to GitHub was deferred by the shared request budget ({})",
                reason.as_str()
            ),
            Self::Protocol => formatter.write_str(
                "GitHub returned an unexpected response while obtaining an installation token",
            ),
        }
    }
}

impl std::error::Error for AuthError {}

/// What an installation token must be able to access.
///
/// A token is minted for one repository and only the permissions the
/// operation needs, so a leaked token is worth as little as possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TokenScope<'a> {
    /// Account that owns the repository.
    pub(crate) owner: &'a str,
    /// Repository name.
    pub(crate) repo: &'a str,
    /// Repository permissions to request and their access levels.
    pub(crate) permissions: &'static [Permission],
}

impl AuthError {
    /// Stable machine-readable code.
    pub(crate) const fn code(&self) -> &'static str {
        match self {
            Self::KeyUnreadable { .. } => "private_key_unreadable",
            Self::KeyTooPermissive { .. } => "private_key_too_permissive",
            Self::KeyInvalid { .. } => "private_key_invalid",
            Self::Signing => "signing_failed",
            Self::AppRejected => "app_rejected",
            Self::InvalidRepository { .. } => "invalid_repository",
            Self::NotInstalled { .. } => "app_not_installed",
            Self::PermissionsUnavailable { .. } => "permissions_unavailable",
            Self::Unavailable => "github_unavailable",
            Self::Deferred(reason) => reason.as_str(),
            Self::Protocol => "unexpected_response",
        }
    }

    /// Whether repeating the invocation later may succeed.
    pub(crate) const fn is_retryable(&self) -> bool {
        matches!(self, Self::Unavailable | Self::Deferred(_))
    }
}

/// Obtains installation tokens for one repository-scoped command operation.
pub(crate) trait TokenProvider {
    /// Mint a token limited to `scope`.
    async fn installation_token(
        &self,
        scope: TokenScope<'_>,
    ) -> Result<InstallationCredential, AuthError>;
}

#[cfg(test)]
pub(crate) mod fake {
    //! A token provider that needs no key and no network.

    use std::cell::Cell;
    use std::future::Future;

    use futures::future::lazy;

    use chrono::{DateTime, Duration, Utc};

    use super::{AuthError, InstallationCredential, TokenProvider, TokenScope};
    use crate::github_app::api::Secret;

    /// A credential for installation 42 expiring `seconds` after the epoch.
    pub(crate) fn credential(token: &str, seconds: i64) -> InstallationCredential {
        InstallationCredential {
            token: Secret::installation_token(token.to_owned(), 42),
            expires_at: DateTime::<Utc>::UNIX_EPOCH + Duration::seconds(seconds),
            installation_id: 42,
        }
    }

    /// Counts requests and answers each with the same outcome.
    pub(crate) struct FakeProvider {
        /// Number of tokens requested.
        pub(crate) calls: Cell<u32>,
        /// Outcome of each request: a token valid for an hour, or an error.
        pub(crate) outcome: Result<&'static str, AuthError>,
    }

    impl FakeProvider {
        /// A provider that issues `token`.
        pub(crate) const fn issuing(token: &'static str) -> Self {
            Self {
                calls: Cell::new(0),
                outcome: Ok(token),
            }
        }

        /// A provider that fails with `error`.
        pub(crate) const fn failing(error: AuthError) -> Self {
            Self {
                calls: Cell::new(0),
                outcome: Err(error),
            }
        }
    }

    impl TokenProvider for FakeProvider {
        fn installation_token(
            &self,
            _scope: TokenScope<'_>,
        ) -> impl Future<Output = Result<InstallationCredential, AuthError>> {
            // Deferred to the first poll, as the real provider's work is, so
            // a future that is never polled counts nothing.
            lazy(|_| {
                self.calls.set(self.calls.get() + 1);
                self.outcome.clone().map(|token| credential(token, 3600))
            })
        }
    }
}
