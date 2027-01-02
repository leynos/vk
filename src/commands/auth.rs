//! Identity selection and App runtime setup for one-shot commands.
//!
//! A host configured for the GitHub App uses the App unless the caller
//! explicitly passes a non-empty `--github-token`. Hosts without host
//! configuration keep the existing personal-token and anonymous behaviour.

use std::path::PathBuf;

use ortho_config::EnvSource;
use tracing::warn;

use crate::VkError;
use crate::api::{Transcript, open_transcript};
use crate::auth::resolve_github_token_in;
use crate::github_app::auth::{Permission, TokenScope, load_signing_key};
use crate::github_app::budget::LedgerStore;
use crate::github_app::clock::SystemClock;
use crate::github_app::graphql::{AppGraphql, AppRuntime, AppRuntimeParts};
use crate::github_app::host_config::{self, HostConfig};
use crate::github_app::http::HyperHttp;

/// How a command authenticates requests to GitHub.
pub(crate) enum CommandIdentity {
    /// Personal or anonymous token authentication.
    Personal(String),
    /// GitHub App installation authentication.
    App(HostConfig),
}

impl CommandIdentity {
    /// Choose the identity for one command invocation.
    ///
    /// An explicit non-empty `--github-token` always selects the personal
    /// path. When no token is given on the command line, a configured App host
    /// selects the App; a host without configuration keeps the existing
    /// personal-token precedence. A broken App configuration or a failed App
    /// token request is reported and never silently falls back to a personal
    /// token.
    ///
    /// The personal path still resolves the configured or environment token
    /// when `--github-token` is absent, matching the previous behaviour.
    ///
    /// # Errors
    ///
    /// Returns [`VkError::AppConfig`] when host configuration exists but is
    /// invalid.
    pub(crate) fn select(
        cli_token: Option<&str>,
        config_token: Option<&str>,
        env: &dyn EnvSource,
    ) -> Result<Self, VkError> {
        if cli_token.is_some_and(|token| !token.is_empty()) {
            return Ok(Self::Personal(resolve_github_token_in(
                cli_token,
                config_token,
                env,
            )));
        }
        match host_config::load_optional(env) {
            Ok(Some(host)) => Ok(Self::App(host)),
            Ok(None) => Ok(Self::Personal(resolve_github_token_in(
                None,
                config_token,
                env,
            ))),
            Err(error) => Err(VkError::AppConfig(Box::new(error))),
        }
    }
}

/// A production App runtime, its optional transcript, and the host settings.
pub(crate) struct AppCommand {
    /// Runtime that owns transport, clock, and ledger state.
    runtime: AppRuntime<HyperHttp, SystemClock>,
    /// Optional shared transcript writer.
    transcript: Option<Transcript>,
}

impl AppCommand {
    /// Build the App runtime for `host`.
    ///
    /// # Errors
    ///
    /// Returns [`VkError::AppAuth`] when the private key cannot be read or
    /// parsed.
    pub(crate) fn new(
        host: HostConfig,
        env: &dyn EnvSource,
        transcript_path: Option<&PathBuf>,
    ) -> Result<Self, VkError> {
        let key = load_signing_key(&host.private_key_path)
            .map_err(|error| VkError::AppAuth(Box::new(error)))?;
        let transcript = match open_transcript(transcript_path.cloned()) {
            Ok(transcript) => transcript,
            Err(error) => {
                warn!("failed to create transcript: {error}");
                None
            }
        };
        let runtime = AppRuntime::new(AppRuntimeParts {
            host,
            key,
            http: HyperHttp::new(),
            clock: SystemClock::new(),
            store: LedgerStore::locate(env),
        });
        Ok(Self {
            runtime,
            transcript,
        })
    }

    /// Mint a scoped token and return a metered GraphQL client using it.
    ///
    /// # Errors
    ///
    /// Returns [`VkError::AppAuth`] when the App is not installed, lacks the
    /// requested permission, or its credentials cannot be used.
    pub(crate) async fn graphql(
        &self,
        scope: TokenScope<'_>,
    ) -> Result<AppGraphql<'_, HyperHttp, SystemClock>, VkError> {
        self.runtime.graphql(scope, self.transcript.clone()).await
    }
}

/// Scope borrowing `repo` with `permissions`.
#[must_use]
pub(crate) fn token_scope<'a>(
    repo: &'a crate::ref_parser::RepoInfo,
    permissions: &'static [Permission],
) -> TokenScope<'a> {
    TokenScope {
        owner: &repo.owner,
        repo: &repo.name,
        permissions,
    }
}

#[cfg(test)]
mod tests {
    //! Tests for command identity selection with an injected environment.

    use ortho_config::MapEnv;
    use tempfile::TempDir;

    use super::CommandIdentity;
    use crate::VkError;
    use crate::fs_access::{open_owned_dir, write_string};

    /// Write a host file with `contents` into a temporary config directory.
    fn home_with_host(contents: &str) -> (TempDir, MapEnv) {
        let dir = tempfile::tempdir().expect("create temporary home");
        let config = dir.path().join("vk");
        open_owned_dir(&config).expect("create vk config directory");
        write_string(&config.join("watch-host.toml"), contents).expect("write host configuration");
        let env = MapEnv::new()
            .with_var("XDG_CONFIG_HOME", dir.path())
            .with_var("GITHUB_TOKEN", "env-token")
            .with_var("VK_GITHUB_TOKEN", "vk-token");
        (dir, env)
    }

    #[test]
    fn explicit_cli_token_selects_personal_identity_even_with_host_config() {
        let (_home, env) = home_with_host("app_id = 42\n");
        let identity = CommandIdentity::select(Some("cli-token"), Some("config-token"), &env)
            .expect("selection succeeds");
        assert!(
            matches!(identity, CommandIdentity::Personal(token) if token == "cli-token"),
            "explicit --github-token must stay personal"
        );
    }

    #[test]
    fn configured_host_selects_app_without_cli_token() {
        let (_home, env) = home_with_host("app_id = 42\n");
        let identity =
            CommandIdentity::select(None, Some("config-token"), &env).expect("selection succeeds");
        let CommandIdentity::App(host) = identity else {
            panic!("configured host must select the App");
        };
        assert_eq!(host.app_id, "42", "host configuration is loaded");
    }

    #[test]
    fn absent_host_config_keeps_personal_precedence() {
        let dir = tempfile::tempdir().expect("create temporary home");
        let env = MapEnv::new()
            .with_var("XDG_CONFIG_HOME", dir.path())
            .with_var("GITHUB_TOKEN", "env-token")
            .with_var("VK_GITHUB_TOKEN", "vk-token");
        let identity =
            CommandIdentity::select(None, Some("config-token"), &env).expect("selection succeeds");
        assert!(
            matches!(identity, CommandIdentity::Personal(token) if token == "vk-token"),
            "personal precedence remains VK_GITHUB_TOKEN, GITHUB_TOKEN, config"
        );
    }

    #[test]
    fn missing_explicit_host_config_is_reported_not_bypassed() {
        let env = MapEnv::new()
            .with_var("VK_WATCH_HOST_CONFIG", "/nonexistent/vk-test-host.toml")
            .with_var("GITHUB_TOKEN", "env-token");
        let Err(error) = CommandIdentity::select(None, Some("config-token"), &env) else {
            panic!("a missing explicit host config must not fall back");
        };
        assert!(
            matches!(error, VkError::AppConfig(_)),
            "a missing explicit host config is an AppConfig error: {error:?}"
        );
    }

    #[test]
    fn invalid_host_config_is_reported_not_bypassed() {
        let (_home, env) = home_with_host("app_id = \"../bad\"\n");
        let Err(error) = CommandIdentity::select(None, Some("config-token"), &env) else {
            panic!("invalid host config must not fall back");
        };
        assert!(
            matches!(error, VkError::AppConfig(_)),
            "invalid config is an AppConfig error: {error:?}"
        );
    }

    #[test]
    fn empty_cli_token_does_not_force_personal_identity() {
        let (_home, env) = home_with_host("app_id = 42\n");
        let identity = CommandIdentity::select(Some(""), Some("config-token"), &env)
            .expect("selection succeeds");
        assert!(
            matches!(identity, CommandIdentity::App(_)),
            "an empty --github-token must not bypass a configured App"
        );
    }

    #[test]
    fn absent_host_and_no_tokens_selects_anonymous_personal_path() {
        let dir = tempfile::tempdir().expect("create temporary home");
        let env = MapEnv::new().with_var("XDG_CONFIG_HOME", dir.path());
        let identity = CommandIdentity::select(None, None, &env).expect("selection succeeds");
        assert!(
            matches!(identity, CommandIdentity::Personal(token) if token.is_empty()),
            "no host config keeps anonymous personal behaviour"
        );
    }
}
