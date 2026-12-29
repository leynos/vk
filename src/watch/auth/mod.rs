//! GitHub App installation credentials for watch.
//!
//! Watch authenticates only as an App installation. [`TokenProvider`] is the
//! port: the one adapter here signs a JSON Web Token (JWT) with a private key
//! held on this host and exchanges it for a short-lived installation token.
//! A helper that keeps the key under another account could implement the
//! same trait later. No personal token is ever consulted.

mod local_key;

use chrono::{DateTime, Utc};
use thiserror::Error;

use super::api::Secret;
use super::budget::Deferral;
use super::diagnostic::{Diagnostic, DiagnosticClass};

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
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub(crate) enum AuthError {
    /// The private key file could not be read.
    #[error("the GitHub App private key at {path} could not be read ({kind})")]
    KeyUnreadable {
        /// Key location.
        path: String,
        /// I/O error category.
        kind: std::io::ErrorKind,
    },
    /// The private key is accessible to other users.
    #[error(
        "the GitHub App private key at {path} is accessible to other users (mode {mode:03o}); \
         run `chmod 600` on it"
    )]
    KeyTooPermissive {
        /// Key location.
        path: String,
        /// Permission bits found.
        mode: u32,
    },
    /// The file is not an RSA private key in PEM form.
    #[error("the file at {path} is not an RSA private key in PEM form")]
    KeyInvalid {
        /// Key location.
        path: String,
    },
    /// The token request could not be signed.
    #[error("the App token request could not be signed")]
    Signing,
    /// GitHub rejected the App's signature or identity.
    #[error("GitHub rejected the App credentials; check app_id and the private key")]
    AppRejected,
    /// The App is not installed on the repository.
    #[error("the GitHub App is not installed on {owner}/{repo}, or the repository does not exist")]
    NotInstalled {
        /// Repository owner.
        owner: String,
        /// Repository name.
        repo: String,
    },
    /// The installation lacks a permission watch needs.
    #[error(
        "the App installation cannot grant the read permissions watch needs: {}",
        permissions.join(", ")
    )]
    PermissionsUnavailable {
        /// Permissions that were requested.
        permissions: &'static [&'static str],
    },
    /// GitHub could not be reached or answered with a server error.
    #[error("GitHub could not be reached while obtaining an installation token")]
    Unavailable,
    /// The shared request budget did not admit a request; nothing was sent.
    #[error("a request to GitHub was deferred by the shared request budget ({})", .0.reason.as_str())]
    Deferred(Deferral),
    /// GitHub answered in an unexpected shape.
    #[error("GitHub returned an unexpected response while obtaining an installation token")]
    Protocol,
    /// Request construction failed before any network access.
    #[error("vk could not build the installation token request")]
    InvalidRequest,
}

/// Repository permissions requested for a pull request watch, all read-only.
/// Contents is what lets the token see the head commit, and with it the
/// checks, of a private repository.
pub(crate) const PULL_REQUEST_PERMISSIONS: &[&str] = &[
    "metadata",
    "contents",
    "pull_requests",
    "checks",
    "statuses",
];

/// Repository permissions requested to watch a pull request's required
/// checks, all read-only. Classic branch protection can be read only with
/// the Administration permission.
pub(crate) const REQUIRED_CHECKS_PERMISSIONS: &[&str] = &[
    "metadata",
    "contents",
    "pull_requests",
    "checks",
    "statuses",
    "administration",
];

/// Repository permissions requested for a workflow run watch, all read-only.
pub(crate) const RUN_PERMISSIONS: &[&str] = &["metadata", "actions"];

/// What an installation token must be able to read.
///
/// A token is minted for one repository and only the read permissions the
/// target needs, so a leaked token is worth as little as possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TokenScope<'a> {
    /// Account that owns the repository.
    pub(crate) owner: &'a str,
    /// Repository name.
    pub(crate) repo: &'a str,
    /// Repository permissions to request, each with read access.
    pub(crate) permissions: &'static [&'static str],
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
            Self::NotInstalled { .. } => "app_not_installed",
            Self::PermissionsUnavailable { .. } => "permissions_unavailable",
            Self::Unavailable => "github_unavailable",
            Self::Deferred(deferral) => deferral.reason.as_str(),
            Self::InvalidRequest | Self::Protocol => "unexpected_response",
        }
    }

    /// Whether repeating the invocation later may succeed.
    pub(crate) const fn is_retryable(&self) -> bool {
        matches!(self, Self::Unavailable | Self::Deferred(_))
    }

    /// Exit class of the failure.
    const fn class(&self) -> DiagnosticClass {
        match self {
            // Nothing was refused: the request was never sent.
            Self::Deferred(_) => DiagnosticClass::ObservationUnavailable,
            _ => DiagnosticClass::Authentication,
        }
    }
}

impl From<AuthError> for Diagnostic {
    fn from(error: AuthError) -> Self {
        let mut diagnostic = Self::new(error.class(), error.code(), error.to_string());
        diagnostic.retryable = error.is_retryable();
        diagnostic
    }
}

/// Obtains installation tokens for a watch target.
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
    use crate::watch::api::Secret;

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

#[cfg(test)]
mod diagnostic_tests {
    //! Stable machine code for local authentication request failures.

    #[test]
    fn local_request_failure_keeps_its_machine_code() {
        assert_eq!(
            super::AuthError::InvalidRequest.code(),
            "unexpected_response",
            "local auth failure retains its documented code"
        );
    }
}
