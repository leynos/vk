//! Command execution helpers for `vk`.
//!
//! This module root owns shared command helpers and re-exports the per-command
//! entry points. Each subcommand lives in its own submodule so the identity
//! selection and request flow stay small and focused.

mod auth;
mod branch;
mod issue;
mod output;
mod pr;
mod resolve;
#[cfg(test)]
mod tests;

pub use issue::run_issue;
pub use pr::run_pr;
pub use resolve::run_resolve;

use ortho_config::EnvSource;
use tracing::warn;

use crate::{GraphQLClient, VkError};

/// Borrow the inputs shared by the three repository commands for one invocation.
/// Keep the original CLI token distinct from the merged credential.
pub(crate) struct RepositoryCommand<'a> {
    /// Global preferences after merging arguments and configuration.
    pub(crate) global: &'a crate::cli_args::GlobalArgs,
    /// Validated default repository, if selected.
    pub(crate) default_repo: crate::ref_parser::DefaultRepo<'a>,
    /// Credential supplied explicitly on the command line.
    pub(crate) cli_token: Option<&'a str>,
    /// Environment used for identity and locale selection.
    pub(crate) env: &'a dyn EnvSource,
}

/// Create a [`GraphQLClient`], falling back to no transcript on failure.
///
/// This attempts to initialize the client with the provided `transcript`.
/// If the transcript cannot be created, it logs a warning and retries
/// without one.
pub(super) fn build_graphql_client(
    token: &str,
    transcript: Option<&std::path::PathBuf>,
) -> Result<GraphQLClient, VkError> {
    match GraphQLClient::new(token, transcript.cloned()) {
        Ok(client) => Ok(client),
        Err(error) => {
            warn!("failed to create transcript: {error}");
            GraphQLClient::new(token, None)
        }
    }
}

/// Warn when authentication is unavailable for the personal path.
pub(super) fn warn_on_missing_token(token: &str) {
    if token.is_empty() {
        warn!("GitHub token not set, using anonymous API access");
    }
}

/// Warn when the terminal locale cannot render the command's emojis.
pub(super) fn warn_on_locale(env: &dyn EnvSource) {
    if !locale_is_utf8(env) {
        warn!("terminal locale is not UTF-8; emojis may not render correctly");
    }
}

/// Return whether `value` names a UTF-8 locale according to `pattern`.
///
/// `None` stands for a pattern that failed to compile, which matches nothing.
fn is_utf8_locale(pattern: Option<&regex::Regex>, value: &str) -> bool {
    pattern.is_some_and(|re| re.is_match(value))
}

/// Return whether the first configured locale variable is UTF-8.
fn locale_is_utf8(env: &dyn EnvSource) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .find_map(|key| env.get(key).and_then(|value| value.into_string().ok()))
        .is_some_and(|value| is_utf8_locale(crate::UTF8_RE.as_ref(), &value))
}
