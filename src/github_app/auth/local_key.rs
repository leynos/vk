//! Mint installation tokens with a private key held on this host.
//!
//! The provider signs a ten-minute JWT as the App, finds the installation
//! that covers the target repository, and asks for a token narrowed to that
//! repository and to the permissions the caller's scope requests.
//!
//! Keeping the key in a file owned by the invoking user keeps it out of
//! worktrees; it does not isolate it from other processes of that user.

use std::path::Path;

use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use hyper::body::Bytes;
use octocrab::jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{AuthError, InstallationCredential, TokenProvider, TokenScope};
use crate::fs_access::{PrivateFileError, read_private_file};
use crate::github_app::api::{ApiClient, ApiError, Secret};
use crate::github_app::budget::is_rate_limited;
use crate::github_app::clock::Clock;
use crate::github_app::http::{HttpError, HttpPort};
use crate::repo_segment::is_valid_segment;

/// Seconds a JWT is back-dated to tolerate clock drift.
const JWT_BACKDATE_SECONDS: i64 = 60;
/// Seconds a JWT stays valid; GitHub's maximum is ten minutes.
const JWT_LIFETIME_SECONDS: i64 = 9 * 60;

/// Read and parse the App's RSA private key.
///
/// # Errors
///
/// Returns an [`AuthError`] when the file cannot be read, is accessible to
/// other users, or is not an RSA key in PEM form.
pub(crate) fn load_signing_key(path: &Path) -> Result<EncodingKey, AuthError> {
    let shown = || path.display().to_string();
    let pem = read_private_file(path).map_err(|error| match error {
        PrivateFileError::Io(error) => AuthError::KeyUnreadable {
            path: shown(),
            kind: error.kind(),
        },
        PrivateFileError::TooPermissive { mode } => AuthError::KeyTooPermissive {
            path: shown(),
            mode,
        },
    })?;
    parse_signing_key(&pem).ok_or_else(|| AuthError::KeyInvalid { path: shown() })
}

/// Parse PEM text as the App's RSA signing key, or `None` when it is not one.
///
/// The parser trusts an `RSA PRIVATE KEY` header without reading the body,
/// so the key signs one throwaway JWT here: a bad key then fails at load,
/// naming its path, rather than at the first request.
fn parse_signing_key(pem: &str) -> Option<EncodingKey> {
    let key = EncodingKey::from_rsa_pem(pem.as_bytes()).ok()?;
    let probe = AppClaims {
        iat: 0,
        exp: 0,
        iss: "",
    };
    encode(&Header::new(Algorithm::RS256), &probe, &key).ok()?;
    Some(key)
}

/// Claims of the App JWT.
#[derive(Debug, Serialize)]
struct AppClaims<'a> {
    /// Issued-at time, back-dated.
    iat: i64,
    /// Expiry time.
    exp: i64,
    /// App ID or client ID.
    iss: &'a str,
}

/// The installation that covers a repository.
#[derive(Debug, Deserialize)]
struct InstallationReply {
    /// Installation ID.
    id: u64,
}

/// A freshly minted installation token.
#[derive(Deserialize)]
struct TokenReply {
    /// The token.
    token: String,
    /// When it expires.
    expires_at: DateTime<Utc>,
}

/// Mints installation tokens in-process.
pub(crate) struct LocalKeyProvider<'a, H, C> {
    /// JWT issuer.
    app_id: &'a str,
    /// Signing key.
    key: EncodingKey,
    /// Authenticated request builder.
    api: ApiClient<'a, H>,
    /// Time source for JWT claims.
    clock: &'a C,
}

impl<'a, H: HttpPort, C: Clock> LocalKeyProvider<'a, H, C> {
    /// Build a provider for `app_id` signing with `key`.
    pub(crate) const fn new(
        app_id: &'a str,
        key: EncodingKey,
        api: ApiClient<'a, H>,
        clock: &'a C,
    ) -> Self {
        Self {
            app_id,
            key,
            api,
            clock,
        }
    }

    /// Sign a short-lived JWT identifying the App.
    fn app_jwt(&self) -> Result<Secret, AuthError> {
        let now = self.clock.now().timestamp();
        let claims = AppClaims {
            iat: now - JWT_BACKDATE_SECONDS,
            exp: now + JWT_LIFETIME_SECONDS,
            iss: self.app_id,
        };
        encode(&Header::new(Algorithm::RS256), &claims, &self.key)
            .map(Secret::app_jwt)
            .map_err(|_| AuthError::Signing)
    }

    /// Find the installation that covers the target repository.
    async fn installation_id(&self, jwt: &Secret, scope: TokenScope<'_>) -> Result<u64, AuthError> {
        let path = format!("/repos/{}/{}/installation", scope.owner, scope.repo);
        let response = self.api.get(&path, jwt).await;
        let response = classify(response, scope, || AuthError::NotInstalled {
            owner: scope.owner.to_owned(),
            repo: scope.repo.to_owned(),
        })?;
        let reply: InstallationReply =
            serde_json::from_slice(response.body()).map_err(|_| AuthError::Protocol)?;
        Ok(reply.id)
    }
}

/// Map a transport result and status to an authentication outcome.
///
/// `not_found` builds the error for a 404, whose meaning depends on the call.
fn classify(
    response: Result<Response<Bytes>, ApiError>,
    scope: TokenScope<'_>,
    not_found: impl FnOnce() -> AuthError,
) -> Result<Response<Bytes>, AuthError> {
    let response = response.map_err(|error| match error {
        ApiError::Http(HttpError::Timeout | HttpError::Transport) => AuthError::Unavailable,
        ApiError::Http(HttpError::BodyTooLarge) | ApiError::InvalidRequest => AuthError::Protocol,
        ApiError::Deferred(deferral) => AuthError::Deferred(deferral.reason),
    })?;
    if is_rate_limited(&response) {
        // A limited 403 says nothing about what the App is permitted.
        return Err(AuthError::Unavailable);
    }
    match response.status() {
        status if status.is_success() => Ok(response),
        StatusCode::UNAUTHORIZED => Err(AuthError::AppRejected),
        StatusCode::NOT_FOUND => Err(not_found()),
        StatusCode::UNPROCESSABLE_ENTITY | StatusCode::FORBIDDEN => {
            Err(AuthError::PermissionsUnavailable {
                permissions: scope.permissions,
            })
        }
        status if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
            Err(AuthError::Unavailable)
        }
        _ => Err(AuthError::Protocol),
    }
}

impl<H: HttpPort, C: Clock> TokenProvider for LocalKeyProvider<'_, H, C> {
    async fn installation_token(
        &self,
        scope: TokenScope<'_>,
    ) -> Result<InstallationCredential, AuthError> {
        if !is_valid_segment(scope.owner) || !is_valid_segment(scope.repo) {
            return Err(AuthError::InvalidRepository {
                owner: scope.owner.to_owned(),
                repo: scope.repo.to_owned(),
            });
        }
        let jwt = self.app_jwt()?;
        let installation_id = self.installation_id(&jwt, scope).await?;
        let permissions: serde_json::Map<String, serde_json::Value> = scope
            .permissions
            .iter()
            .map(|permission| {
                (
                    permission.name.to_owned(),
                    json!(permission.access.as_str()),
                )
            })
            .collect();
        let body = json!({ "repositories": [scope.repo], "permissions": permissions });
        let path = format!("/app/installations/{installation_id}/access_tokens");
        let response = self.api.post(&path, &jwt, &body).await;
        let response = classify(response, scope, || AuthError::AppRejected)?;
        let reply: TokenReply =
            serde_json::from_slice(response.body()).map_err(|_| AuthError::Protocol)?;
        Ok(InstallationCredential {
            token: Secret::installation_token(reply.token, installation_id),
            expires_at: reply.expires_at,
            installation_id,
        })
    }
}

#[cfg(test)]
#[path = "local_key_tests.rs"]
mod tests;
