//! Obtaining the first installation token of a watch.
//!
//! Starting is bounded by the same deadline as observing and can be
//! cancelled in the same way; a request the shared budget defers is waited
//! out like a deferred read.

use std::future::Future;
use std::pin::Pin;

use super::Session;
use crate::watch::auth::{AuthError, InstallationCredential, TokenProvider};
use crate::watch::budget::DeferralReason;
use crate::watch::clock::Clock;
use crate::watch::diagnostic::Diagnostic;
use crate::watch::http::{HttpPort, StreamPort};
use crate::watch::outcome::stop_diagnostic;
use crate::watch::reducer::{Blocking, Stop};

impl<H: HttpPort + StreamPort, C: Clock, P: TokenProvider> Session<'_, H, C, P> {
    /// Obtain the first installation token within the deadline.
    ///
    /// A request the shared budget defers is asked for again after a polling
    /// pause, as a deferred read would be.
    pub(super) async fn authenticate<F>(
        &self,
        mut cancel: Pin<&mut F>,
    ) -> Result<InstallationCredential, Diagnostic>
    where
        F: Future<Output = ()>,
    {
        let mut blocking = Blocking::Starting;
        loop {
            match self.request_token(cancel.as_mut(), blocking).await? {
                Ok(credential) => return Ok(credential),
                Err(reason) => blocking = Blocking::Deferred(reason),
            }
            self.pause_before_retry(cancel.as_mut()).await?;
        }
    }

    /// Ask for a token once; the inner error is a deferral to wait out.
    async fn request_token<F>(
        &self,
        cancel: Pin<&mut F>,
        blocking: Blocking,
    ) -> Result<Result<InstallationCredential, DeferralReason>, Diagnostic>
    where
        F: Future<Output = ()>,
    {
        let remaining = self.plan.timeout.saturating_sub(self.clock.elapsed());
        if remaining.is_zero() {
            // Nothing is requested once the deadline has passed.
            return Err(starting_timeout(blocking));
        }
        tokio::select! {
            biased;
            () = cancel => Err(stop_diagnostic(Stop::Interrupted)),
            result = self.provider.installation_token(self.plan.token_scope()) => {
                match result {
                    Ok(credential) => Ok(Ok(credential)),
                    Err(AuthError::Deferred(reason)) => Ok(Err(reason)),
                    Err(error) => Err(self.plan.authentication_diagnostic(error)),
                }
            }
            () = self.clock.sleep(remaining) => Err(starting_timeout(blocking)),
        }
    }

    /// Wait one polling pause before asking again, without outliving the
    /// deadline.
    async fn pause_before_retry<F>(&self, cancel: Pin<&mut F>) -> Result<(), Diagnostic>
    where
        F: Future<Output = ()>,
    {
        let remaining = self.plan.timeout.saturating_sub(self.clock.elapsed());
        let pause = self
            .clock
            .jitter(self.host.poll_min, self.host.poll_max)
            .min(remaining);
        tokio::select! {
            biased;
            () = cancel => Err(stop_diagnostic(Stop::Interrupted)),
            () = self.clock.sleep(pause) => Ok(()),
        }
    }
}

/// The diagnostic for a deadline that expired before anything was read.
fn starting_timeout(blocking: Blocking) -> Diagnostic {
    stop_diagnostic(Stop::Timeout {
        last: None,
        blocking,
    })
}
