//! Tests for minting installation tokens with a local key.
//!
//! The key pair under `tests/fixtures/watch/` is a throwaway generated for
//! these tests. It authenticates nothing.

use std::path::{Path, PathBuf};

use octocrab::jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
use rstest::{fixture, rstest};
use serde::Deserialize;
use serde_json::json;

use super::{LocalKeyProvider, load_signing_key};
use crate::fs_access::{read_to_string, write_string};
use crate::github_app::api::{ApiClient, ApiOrigin, RequestCounts};
use crate::github_app::auth::{AuthError, PULL_REQUEST_PERMISSIONS, TokenProvider, TokenScope};
use crate::github_app::budget::fake::OpenBudget;
use crate::github_app::clock::fake::FakeClock;
use crate::github_app::http::HttpError;
use crate::github_app::http::fake::FakeHttp;
use crate::github_app::permissions::RESOLVE_COMMAND_PERMISSIONS;
use crate::watch::target::PullRequestTarget;

/// App ID used as the JWT issuer.
const APP_ID: &str = "6169914";

/// Path of a file in the watch fixture directory.
fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/watch")
        .join(name)
}

/// The pull request every test targets.
#[fixture]
fn target() -> PullRequestTarget {
    PullRequestTarget {
        repository: crate::repo_slug::RepoSlug::new("octo", "widgets").expect("valid repository"),
        number: crate::identifiers::ResourceNumber::parse(7).expect("valid PR number"),
    }
}

/// Claims this test reads back from the signed JWT.
#[derive(Debug, Deserialize)]
struct Claims {
    /// Issuer.
    iss: String,
    /// Issued-at.
    iat: i64,
    /// Expiry.
    exp: i64,
}

/// Mint a token for `scope` against `http` and return the result.
async fn mint_scope(
    http: &FakeHttp,
    scope: TokenScope<'_>,
) -> Result<crate::github_app::auth::InstallationCredential, AuthError> {
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let clock = FakeClock::new();
    clock.advance(std::time::Duration::from_hours(500_000));
    let (_directory, key_path) = owner_only_key_copy(0o600);
    let key = load_signing_key(&key_path).expect("fixture key loads");
    let provider = LocalKeyProvider::new(
        APP_ID,
        key,
        ApiClient::new(http, &origin, &counts, &budget),
        &clock,
    );
    provider.installation_token(scope).await
}

/// Mint a watch token against `http` and return the result.
async fn mint(
    http: &FakeHttp,
    target: &PullRequestTarget,
) -> Result<crate::github_app::auth::InstallationCredential, AuthError> {
    mint_scope(http, target.token_scope()).await
}

#[rstest]
#[tokio::test]
async fn mints_a_repository_scoped_read_only_token(target: PullRequestTarget) {
    let http = FakeHttp::default();
    http.reply(200, &json!({ "id": 42 })).reply(
        201,
        &json!({ "token": "ghs_fixture", "expires_at": "2027-01-15T09:00:00Z" }),
    );

    let credential = mint(&http, &target).await.expect("token is minted");

    assert_eq!(credential.installation_id, 42, "installation is recorded");
    assert_eq!(
        credential.expires_at.to_rfc3339(),
        "2027-01-15T09:00:00+00:00",
        "expiry is taken from GitHub's reply"
    );
    let sent = http.sent();
    let [lookup, exchange] = sent.as_slice() else {
        panic!("expected exactly two requests, got {sent:?}");
    };
    assert_eq!(
        (lookup.method.as_str(), lookup.url.as_str()),
        (
            "GET",
            "https://api.github.com/repos/octo/widgets/installation"
        ),
        "the installation is found through the target repository"
    );
    assert_eq!(
        (exchange.method.as_str(), exchange.url.as_str()),
        (
            "POST",
            "https://api.github.com/app/installations/42/access_tokens"
        ),
        "the token is requested for that installation"
    );
    assert_eq!(
        exchange.body,
        json!({
            "repositories": ["widgets"],
            "permissions": {
                "metadata": "read",
                "contents": "read",
                "pull_requests": "read",
                "checks": "read",
                "statuses": "read"
            }
        }),
        "the token is narrowed to one repository and read-only permissions"
    );
}

#[rstest]
#[tokio::test]
async fn requests_each_permission_at_its_scope_access_level() {
    let http = FakeHttp::default();
    http.reply(200, &json!({ "id": 42 })).reply(
        201,
        &json!({ "token": "ghs_fixture", "expires_at": "2027-01-15T09:00:00Z" }),
    );
    let scope = TokenScope {
        owner: "octo",
        repo: "widgets",
        permissions: RESOLVE_COMMAND_PERMISSIONS,
    };

    mint_scope(&http, scope).await.expect("token is minted");

    let sent = http.sent();
    let exchange = sent.get(1).expect("token exchange is sent second");
    assert_eq!(
        exchange.body,
        json!({
            "repositories": ["widgets"],
            "permissions": {
                "metadata": "read",
                "pull_requests": "read",
                "contents": "write"
            }
        }),
        "each permission carries its own access level"
    );
}

#[rstest]
#[case::query_in_owner("owner?x", "widgets")]
#[case::query_in_repo("octo", "widgets?x")]
#[case::traversal("..", "widgets")]
#[tokio::test]
async fn rejects_unsafe_repository_segments_before_signing_or_sending(
    #[case] owner: &str,
    #[case] repo: &str,
) {
    let http = FakeHttp::default();

    let error = mint_scope(
        &http,
        TokenScope {
            owner,
            repo,
            permissions: PULL_REQUEST_PERMISSIONS,
        },
    )
    .await
    .expect_err("unsafe segments are refused");

    assert_eq!(
        error,
        AuthError::InvalidRepository {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
        },
        "the invalid repository is named without a request"
    );
    assert!(
        http.sent().is_empty(),
        "nothing is signed or sent for an unsafe repository"
    );
}

#[rstest]
#[tokio::test]
async fn signs_a_short_lived_rs256_jwt_as_the_app(target: PullRequestTarget) {
    let http = FakeHttp::default();
    http.reply(200, &json!({ "id": 42 })).reply(
        201,
        &json!({ "token": "ghs_fixture", "expires_at": "2027-01-15T09:00:00Z" }),
    );
    mint(&http, &target).await.expect("token is minted");

    let sent = http.sent();
    let jwt = sent
        .first()
        .and_then(|request| request.authorization.strip_prefix("Bearer "))
        .expect("the lookup carries a bearer JWT");
    let public = read_to_string(&fixture_path("throwaway-app-key.public.txt"))
        .expect("fixture public key is readable");
    let key = DecodingKey::from_rsa_pem(public.as_bytes()).expect("fixture public key parses");
    let mut validation = Validation::new(Algorithm::RS256);
    // The fake clock is not the wall clock, so expiry is checked by hand.
    validation.validate_exp = false;
    validation.required_spec_claims.clear();
    let claims = decode::<Claims>(jwt, &key, &validation)
        .expect("the JWT verifies against the fixture public key")
        .claims;

    assert_eq!(claims.iss, APP_ID, "the issuer is the App ID");
    assert_eq!(claims.iat, 1_800_000_000 - 60, "issued-at is back-dated");
    assert_eq!(
        claims.exp,
        1_800_000_000 + 9 * 60,
        "expiry lies ahead, and within GitHub's ten-minute limit of issue: {claims:?}"
    );
}

#[rstest]
#[case::bad_signature(401, AuthError::AppRejected)]
#[case::not_installed(
    404,
    AuthError::NotInstalled { owner: "octo".to_owned(), repo: "widgets".to_owned() }
)]
#[case::server_error(503, AuthError::Unavailable)]
#[case::rate_limited(429, AuthError::Unavailable)]
#[case::unexpected(418, AuthError::Protocol)]
#[tokio::test]
async fn classifies_installation_lookup_failures(
    target: PullRequestTarget,
    #[case] status: u16,
    #[case] expected: AuthError,
) {
    let http = FakeHttp::default();
    http.reply(status, &json!({ "message": "no" }));
    let error = mint(&http, &target).await.expect_err("lookup fails");
    assert_eq!(
        error, expected,
        "unexpected classification of HTTP {status}"
    );
    assert_eq!(
        http.sent().len(),
        1,
        "no token is requested after a failed lookup"
    );
}

#[rstest]
#[case::permission_not_granted(
    422,
    &[],
    AuthError::PermissionsUnavailable { permissions: PULL_REQUEST_PERMISSIONS }
)]
#[case::forbidden(
    403,
    &[],
    AuthError::PermissionsUnavailable { permissions: PULL_REQUEST_PERMISSIONS }
)]
#[case::rate_limited_forbidden(403, &[("retry-after", "60")], AuthError::Unavailable)]
#[case::exhausted_forbidden(403, &[("x-ratelimit-remaining", "0")], AuthError::Unavailable)]
#[case::installation_gone(404, &[], AuthError::AppRejected)]
#[tokio::test]
async fn classifies_token_exchange_failures(
    target: PullRequestTarget,
    #[case] status: u16,
    #[case] headers: &[(&str, &str)],
    #[case] expected: AuthError,
) {
    let http = FakeHttp::default();
    http.reply(200, &json!({ "id": 42 }))
        .reply_with(status, headers, &json!({ "message": "no" }));
    let error = mint(&http, &target).await.expect_err("exchange fails");
    assert_eq!(
        error, expected,
        "unexpected classification of HTTP {status}"
    );
}

#[rstest]
#[case::timeout(HttpError::Timeout, AuthError::Unavailable)]
#[case::transport(HttpError::Transport, AuthError::Unavailable)]
#[case::oversized(HttpError::BodyTooLarge, AuthError::Protocol)]
#[tokio::test]
async fn classifies_transport_failures(
    target: PullRequestTarget,
    #[case] failure: HttpError,
    #[case] expected: AuthError,
) {
    let http = FakeHttp::default();
    http.fail(failure);
    let error = mint(&http, &target).await.expect_err("transport fails");
    assert_eq!(error, expected, "unexpected classification of {failure:?}");
}

#[rstest]
#[tokio::test]
async fn a_malformed_reply_is_a_protocol_error(target: PullRequestTarget) {
    let http = FakeHttp::default();
    http.reply(200, &json!({ "id": 42 }))
        .reply(201, &json!({ "token": 5 }));
    let error = mint(&http, &target).await.expect_err("reply is malformed");
    assert_eq!(
        error,
        AuthError::Protocol,
        "a malformed token reply is not trusted"
    );
}

#[rstest]
#[tokio::test]
async fn the_token_never_appears_in_debug_output(target: PullRequestTarget) {
    let http = FakeHttp::default();
    http.reply(200, &json!({ "id": 42 })).reply(
        201,
        &json!({ "token": "ghs_fixture", "expires_at": "2027-01-15T09:00:00Z" }),
    );
    let credential = mint(&http, &target).await.expect("token is minted");
    let shown = format!("{credential:?}");
    assert!(
        !shown.contains("ghs_fixture"),
        "a credential's debug form must redact the token: {shown}"
    );
}

/// Copy the fixture key into a temporary directory with `mode`.
///
/// Git does not preserve owner-only permissions, so the checked-in fixture
/// cannot be loaded in place.
fn owner_only_key_copy(mode: u32) -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("key.txt");
    let key = read_to_string(&fixture_path("throwaway-app-key.private.txt"))
        .expect("fixture key is readable");
    write_string(&path, &key).expect("write key copy");
    set_mode(&path, mode);
    (directory, path)
}

/// Set permission bits where the platform has them.
fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    crate::fs_access::set_mode(path, mode).expect("set mode");
    #[cfg(not(unix))]
    let _ = (path, mode);
}

#[path = "local_key_tests/key_tests.rs"]
mod key_tests;
