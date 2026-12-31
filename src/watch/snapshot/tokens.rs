//! Keep reads authenticated across a long observation.

use std::cell::RefCell;

use std::time::Duration;

use chrono::Duration as ChronoDuration;

use crate::watch::api::Secret;
use crate::watch::auth::{AuthError, InstallationCredential, TokenProvider, TokenScope};
use crate::watch::clock::Clock;
use crate::watch::reducer::FetchFailure;
use crate::watch::telemetry;

/// The latest a token is renewed before it expires.
const RENEWAL_MARGIN: Duration = Duration::from_mins(5);
/// The most that jitter brings renewal forward. Each invocation draws its
/// own, so that watches started together do not all renew at one instant.
const RENEWAL_JITTER: Duration = Duration::from_mins(1);

/// The installation token a snapshot source reads with.
///
/// Shared by one invocation's snapshot source and event listener, so that
/// both read with the same token; nothing is cached beyond the invocation.
pub(crate) struct Tokens<'a, C, P> {
    /// Time source.
    clock: &'a C,
    /// Mints a replacement before the token expires.
    provider: &'a P,
    /// What a replacement must be able to read.
    scope: TokenScope<'a>,
    /// Current token.
    credential: RefCell<InstallationCredential>,
    /// How long before expiry this invocation renews: the margin plus the
    /// jitter drawn when the watch began.
    margin: Duration,
}

impl<'a, C: Clock, P> Tokens<'a, C, P> {
    /// Clock shared with the required-check cache.
    pub(crate) const fn clock(&self) -> &'a C {
        self.clock
    }

    /// Current installation for result provenance, including after renewal.
    pub(crate) fn installation_id(&self) -> u64 {
        self.credential.borrow().installation_id
    }

    /// Hold `credential`, renewing it through `provider` with `scope`.
    pub(crate) fn new(
        clock: &'a C,
        provider: &'a P,
        scope: TokenScope<'a>,
        credential: InstallationCredential,
    ) -> Self {
        Self {
            clock,
            provider,
            scope,
            credential: RefCell::new(credential),
            margin: clock.jitter(RENEWAL_MARGIN, RENEWAL_MARGIN + RENEWAL_JITTER),
        }
    }

    /// How long until the token is due for renewal; zero when it is due.
    ///
    /// A connection opened with the token should not outlive this. The
    /// answer is about the token held now: a caller that keeps a connection
    /// must ask when it opens the connection, not later, because another
    /// reader may have renewed the token in between.
    pub(crate) fn renewal_due_in(&self) -> Duration {
        let margin = ChronoDuration::from_std(self.margin).unwrap_or(ChronoDuration::MAX);
        let renew_at = self.credential.borrow().expires_at - margin;
        (renew_at - self.clock.now()).to_std().unwrap_or_default()
    }

    /// The token held now. It never renews: call `fresh` when the token may
    /// be due.
    pub(crate) fn token(&self) -> Secret {
        self.credential.borrow().token.clone()
    }
}

impl<C: Clock, P: TokenProvider> Tokens<'_, C, P> {
    /// Renew the token when it is due, then return it.
    ///
    /// This is the command callers should use: it renews and reads in one
    /// step, so a caller cannot forget the renewal and then read a stale
    /// token, which `token` alone cannot reveal.
    ///
    /// Renewal never extends the watch deadline; it only keeps reads
    /// authenticated.
    ///
    /// # Errors
    ///
    /// Returns how the read fails when a due renewal does: transiently when
    /// GitHub could not be reached, deferred when the shared budget held the
    /// request back, and by its own cause when the key or the answer is
    /// unusable.
    pub(crate) async fn fresh(&self) -> Result<Secret, FetchFailure> {
        self.renew_if_due().await?;
        Ok(self.token())
    }

    /// Replace the held token when it is close to expiry, and count how the
    /// renewal ended. Read the token afterwards with `fresh`, or with
    /// `token` once no renewal is due.
    async fn renew_if_due(&self) -> Result<(), FetchFailure> {
        if !self.renewal_due_in().is_zero() {
            return Ok(());
        }
        let renewed = self.provider.installation_token(self.scope).await;
        telemetry::record_token_renewal(renewal_outcome(renewed.as_ref().err()));
        let renewed = renewed.map_err(|error| fetch_failure(&error))?;
        self.credential.replace(renewed);
        Ok(())
    }
}

/// Classify a credential fault by where it lies.
///
/// An access denial means the installation cannot read the target; a signing
/// fault means the key or the request could not be used; a protocol fault
/// means GitHub answered in a shape that was not expected. Each is kept
/// distinct so the diagnostic names the real cause, and the match is
/// exhaustive so a new [`AuthError`] cannot be folded into "access denied" by
/// accident.
fn fetch_failure(error: &AuthError) -> FetchFailure {
    match error {
        AuthError::Deferred(reason) => FetchFailure::Deferred(*reason),
        AuthError::Unavailable => FetchFailure::Transient,
        AuthError::KeyUnreadable { .. }
        | AuthError::KeyTooPermissive { .. }
        | AuthError::KeyInvalid { .. }
        | AuthError::Signing => FetchFailure::Signing,
        AuthError::InvalidRequest => FetchFailure::InvalidRequest,
        AuthError::Protocol => FetchFailure::Protocol,
        AuthError::AppRejected
        | AuthError::NotInstalled { .. }
        | AuthError::PermissionsUnavailable { .. } => FetchFailure::AccessDenied,
    }
}

/// How a renewal ended, as a metric label.
const fn renewal_outcome(error: Option<&AuthError>) -> &'static str {
    match error {
        None => "renewed",
        Some(AuthError::Deferred(_)) => "deferred",
        Some(AuthError::Unavailable) => "transient",
        Some(
            AuthError::KeyUnreadable { .. }
            | AuthError::KeyTooPermissive { .. }
            | AuthError::KeyInvalid { .. }
            | AuthError::Signing,
        ) => "signing",
        Some(AuthError::InvalidRequest) => "invalid_request",
        Some(AuthError::Protocol) => "protocol",
        Some(
            AuthError::AppRejected
            | AuthError::NotInstalled { .. }
            | AuthError::PermissionsUnavailable { .. },
        ) => "denied",
    }
}

#[cfg(test)]
mod tests {
    //! Tests for token renewal.

    use rstest::rstest;

    use super::Tokens;
    use crate::watch::api::Secret;
    use crate::watch::auth::fake::{FakeProvider, credential};
    use crate::watch::auth::{AuthError, PULL_REQUEST_PERMISSIONS, TokenScope};
    use crate::watch::budget::DeferralReason;
    use crate::watch::clock::fake::FakeClock;
    use crate::watch::reducer::FetchFailure;
    use crate::watch::telemetry::recorded;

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
        ask_at(&FakeClock::new(), expiry_seconds, provider).await
    }

    /// Ask for the token by `clock`, which also draws the renewal jitter.
    async fn ask_at(clock: &FakeClock, expiry_seconds: i64, provider: FakeProvider) -> Asked {
        let scope = TokenScope {
            owner: "octo",
            repo: "widgets",
            permissions: PULL_REQUEST_PERMISSIONS,
        };
        let held = credential("ghs_first", expiry_seconds);
        let tokens = Tokens::new(clock, &provider, scope, held);
        let token = tokens.fresh().await;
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
    #[case::inside_the_jittered_margin(359, "ghs_renewed", 1)]
    #[case::outside_it(361, "ghs_first", 0)]
    #[tokio::test]
    async fn jitter_moves_renewal_up_to_a_minute_earlier(
        #[case] expiry_seconds: i64,
        #[case] expected: &str,
        #[case] renewals: u32,
    ) {
        let clock = FakeClock::with_most_jitter();
        let asked = ask_at(&clock, expiry_seconds, FakeProvider::issuing("ghs_renewed")).await;
        assert_eq!(
            (asked.token, asked.renewals),
            (
                Ok(Secret::installation_token(expected.to_owned(), 42)),
                renewals
            ),
            "watches started together must not all renew at the same instant"
        );
    }

    #[rstest]
    #[case::unavailable(AuthError::Unavailable, FetchFailure::Transient)]
    #[case::rejected(AuthError::AppRejected, FetchFailure::AccessDenied)]
    #[case::not_installed(
        AuthError::NotInstalled { owner: "octo".to_owned(), repo: "widgets".to_owned() },
        FetchFailure::AccessDenied
    )]
    #[case::signing(AuthError::Signing, FetchFailure::Signing)]
    #[case::key_invalid(
        AuthError::KeyInvalid { path: "app.pem".to_owned() },
        FetchFailure::Signing
    )]
    #[case::local(AuthError::InvalidRequest, FetchFailure::InvalidRequest)]
    #[case::protocol(AuthError::Protocol, FetchFailure::Protocol)]
    #[case::deferred(
        AuthError::Deferred(crate::watch::budget::Deferral{reason:DeferralReason::Reserve,until:None}),
        FetchFailure::Deferred(crate::watch::budget::Deferral{reason:DeferralReason::Reserve,until:None})
    )]
    #[case::fallback_cooldown(
        AuthError::Deferred(crate::watch::budget::Deferral{
            reason:DeferralReason::Cooldown,
            until:Some(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH + chrono::Duration::seconds(60))
        }),
        FetchFailure::Deferred(crate::watch::budget::Deferral{
            reason:DeferralReason::Cooldown,
            until:Some(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH + chrono::Duration::seconds(60))
        })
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

    #[rstest]
    #[case::renewed(None, "renewed")]
    #[case::unavailable(Some(AuthError::Unavailable), "transient")]
    #[case::rejected(Some(AuthError::AppRejected), "denied")]
    #[case::signing(Some(AuthError::Signing), "signing")]
    #[case::key_invalid(Some(AuthError::KeyInvalid { path: "app.pem".to_owned() }), "signing")]
    #[case::protocol(Some(AuthError::Protocol), "protocol")]
    #[case::local(Some(AuthError::InvalidRequest), "invalid_request")]
    #[case::deferred(Some(AuthError::Deferred(crate::watch::budget::Deferral{reason:DeferralReason::Reserve,until:None})), "deferred")]
    #[tokio::test]
    async fn each_renewal_is_counted_by_outcome(
        #[case] error: Option<AuthError>,
        #[case] outcome: &str,
    ) {
        let provider = error.map_or_else(
            || FakeProvider::issuing("ghs_renewed"),
            FakeProvider::failing,
        );
        let counted = recorded("vk.watch.token.renewals.total", || ask(120, provider)).await;
        assert_eq!(
            counted,
            [(vec![format!("outcome={outcome}")], 1)],
            "a renewal is counted once, by how it ended"
        );
    }

    #[tokio::test]
    async fn a_token_still_fresh_is_not_counted_as_renewed() {
        let counted = recorded("vk.watch.token.renewals.total", || {
            ask(3600, FakeProvider::issuing("ghs_renewed"))
        })
        .await;
        assert!(counted.is_empty(), "no renewal took place: {counted:?}");
    }

    #[tokio::test]
    async fn reading_the_token_never_renews_it() {
        let provider = FakeProvider::issuing("ghs_renewed");
        let scope = TokenScope {
            owner: "octo",
            repo: "widgets",
            permissions: PULL_REQUEST_PERMISSIONS,
        };
        let clock = FakeClock::new();
        let tokens = Tokens::new(&clock, &provider, scope, credential("ghs_first", -1));

        let token = tokens.token();

        assert_eq!(
            (token, provider.calls.get()),
            (Secret::installation_token("ghs_first".to_owned(), 42), 0),
            "the read returns the token held, even when it is due, and asks nobody"
        );
    }
}
