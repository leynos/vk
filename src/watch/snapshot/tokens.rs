//! Keep reads authenticated across a long observation.

use std::cell::RefCell;

use chrono::Duration as ChronoDuration;

use crate::watch::api::Secret;
use crate::watch::auth::{AuthError, InstallationCredential, TokenProvider, TokenScope};
use crate::watch::clock::Clock;
use crate::watch::reducer::FetchFailure;

/// Minutes before expiry at which the token is renewed.
const RENEWAL_MARGIN_MINUTES: i64 = 5;

/// The installation token a snapshot source reads with.
///
/// Shared by one invocation's snapshot source and event listener, so that
/// both read with the same token; nothing is cached beyond the invocation.
pub(crate) struct Tokens<'a, C, P> {
    /// Time source.
    pub(crate) clock: &'a C,
    /// Mints a replacement before the token expires.
    pub(crate) provider: &'a P,
    /// What a replacement must be able to read.
    pub(crate) scope: TokenScope<'a>,
    /// Current token.
    pub(crate) credential: RefCell<InstallationCredential>,
}

impl<C: Clock, P: TokenProvider> Tokens<'_, C, P> {
    /// The token to read with, renewed first when it is close to expiry.
    ///
    /// Renewal never extends the watch deadline; it only keeps reads
    /// authenticated.
    ///
    /// # Errors
    ///
    /// Returns how the read fails when a due renewal does: transiently when
    /// GitHub could not be reached, otherwise as access denied.
    pub(crate) async fn current(&self) -> Result<Secret, FetchFailure> {
        if self.renewal_due_in().is_zero() {
            let renewed =
                self.provider.installation_token(self.scope).await.map_err(
                    |error| match error {
                        AuthError::Deferred(reason) => FetchFailure::Deferred(reason),
                        error if error.is_retryable() => FetchFailure::Transient,
                        _ => FetchFailure::AccessDenied,
                    },
                )?;
            self.credential.replace(renewed);
        }
        Ok(self.credential.borrow().token.clone())
    }
}

impl<C: Clock, P> Tokens<'_, C, P> {
    /// How long until the token is due for renewal; zero when it is due.
    ///
    /// A connection opened with the token should not outlive this.
    pub(crate) fn renewal_due_in(&self) -> std::time::Duration {
        let renew_at =
            self.credential.borrow().expires_at - ChronoDuration::minutes(RENEWAL_MARGIN_MINUTES);
        (renew_at - self.clock.now()).to_std().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    //! Tests for token renewal.

    use std::cell::RefCell;

    use rstest::rstest;

    use super::Tokens;
    use crate::watch::api::Secret;
    use crate::watch::auth::fake::{FakeProvider, credential};
    use crate::watch::auth::{AuthError, PULL_REQUEST_PERMISSIONS, TokenScope};
    use crate::watch::budget::DeferralReason;
    use crate::watch::clock::fake::FakeClock;
    use crate::watch::reducer::FetchFailure;

    /// What asking for the current token produced.
    struct Asked {
        /// The token, or how the read fails.
        token: Result<Secret, FetchFailure>,
        /// Tokens requested from the provider.
        renewals: u32,
    }

    /// Ask for the token when the one held expires `expiry_seconds` after
    /// the fake clock's epoch.
    async fn ask(expiry_seconds: i64, provider: FakeProvider) -> Asked {
        let clock = FakeClock::new();
        let tokens = Tokens {
            clock: &clock,
            provider: &provider,
            scope: TokenScope {
                owner: "octo",
                repo: "widgets",
                permissions: PULL_REQUEST_PERMISSIONS,
            },
            credential: RefCell::new(credential("ghs_first", expiry_seconds)),
        };
        let token = tokens.current().await;
        Asked {
            token,
            renewals: provider.calls.get(),
        }
    }

    #[rstest]
    #[case::fresh(3600, "ghs_first", 0)]
    #[case::just_outside_the_margin(301, "ghs_first", 0)]
    #[case::at_the_margin(300, "ghs_renewed", 1)]
    #[case::nearly_expired(120, "ghs_renewed", 1)]
    #[case::expired(-1, "ghs_renewed", 1)]
    #[tokio::test]
    async fn a_token_is_renewed_within_five_minutes_of_expiry(
        #[case] expiry_seconds: i64,
        #[case] expected: &str,
        #[case] renewals: u32,
    ) {
        let asked = ask(expiry_seconds, FakeProvider::issuing("ghs_renewed")).await;
        assert_eq!(
            asked.token,
            Ok(Secret::installation_token(expected.to_owned(), 42)),
            "unexpected token for one expiring in {expiry_seconds}s"
        );
        assert_eq!(asked.renewals, renewals, "unexpected number of renewals");
    }

    #[rstest]
    #[case::unavailable(AuthError::Unavailable, FetchFailure::Transient)]
    #[case::rejected(AuthError::AppRejected, FetchFailure::AccessDenied)]
    #[case::deferred(
        AuthError::Deferred(DeferralReason::Reserve),
        FetchFailure::Deferred(DeferralReason::Reserve)
    )]
    #[tokio::test]
    async fn a_failed_renewal_fails_the_read(
        #[case] error: AuthError,
        #[case] expected: FetchFailure,
    ) {
        let asked = ask(120, FakeProvider::failing(error)).await;
        assert_eq!(
            asked.token,
            Err(expected),
            "an expiring token is never used after a failed renewal"
        );
    }
}
