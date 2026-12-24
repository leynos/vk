//! Obtaining the first installation token of a watch.
//!
//! Starting is bounded by the same deadline as observing and can be
//! cancelled in the same way; a request the shared budget defers is waited
//! out like a deferred read.

use std::future::Future;
use std::pin::Pin;

use super::Session;
use crate::github_app::auth::{AuthError, InstallationCredential, TokenProvider};
use crate::github_app::budget::DeferralReason;
use crate::github_app::clock::Clock;
use crate::github_app::http::{HttpPort, StreamPort};
use crate::watch::diagnostic::Diagnostic;
use crate::watch::observe::ProgressSink;
use crate::watch::outcome::stop_diagnostic;
use crate::watch::reducer::{Blocking, Progress, Stop};

impl<H: HttpPort + StreamPort, C: Clock, P: TokenProvider> Session<'_, H, C, P> {
    /// Obtain the first installation token within the deadline.
    ///
    /// A request the shared budget defers is asked for again after a polling
    /// pause, as a deferred read would be.
    ///
    /// The reason for a deferral is reported to `sink` when it changes, so a
    /// watch held back before its first token does not look stalled.
    pub(super) async fn authenticate<F>(
        &self,
        mut cancel: Pin<&mut F>,
        sink: &mut dyn ProgressSink,
    ) -> Result<InstallationCredential, Diagnostic>
    where
        F: Future<Output = ()>,
    {
        let mut blocking = Blocking::Starting;
        loop {
            let reason = match self.request_token(cancel.as_mut(), blocking).await? {
                Ok(credential) => return Ok(credential),
                Err(reason) => Blocking::Deferred(reason),
            };
            if std::mem::replace(&mut blocking, reason) != reason {
                // As in the driver, output nobody reads ends the watch.
                sink.report(&Progress::Blocked(reason))
                    .map_err(|_| stop_diagnostic(Stop::Interrupted))?;
            }
            sink.idle(self.clock.elapsed())
                .map_err(|_| stop_diagnostic(Stop::Interrupted))?;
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
            result = self.first_token() => {
                // An answer that arrives after the deadline is too late,
                // whatever it says.
                if self.clock.elapsed() >= self.plan.timeout {
                    return Err(starting_timeout(blocking));
                }
                match result {
                    Ok(credential) => Ok(Ok(credential)),
                    Err(AuthError::Deferred(reason)) => Ok(Err(reason)),
                    Err(error) => Err(self.plan.authentication_diagnostic(error)),
                }
            }
            () = self.clock.sleep(remaining) => Err(starting_timeout(blocking)),
        }
    }

    /// Ask for the token the plan needs.
    ///
    /// A refusal does not say which permission is missing. When required
    /// checks asked for more than the target itself needs, the target's own
    /// permissions are asked for once: only if those are granted is it the
    /// policy, and not the target, that cannot be read.
    async fn first_token(&self) -> Result<InstallationCredential, AuthError> {
        let wanted = self.plan.token_scope();
        let baseline = self.plan.target.token_scope();
        let refusal = match self.provider.installation_token(wanted).await {
            Err(error @ AuthError::PermissionsUnavailable { .. })
                if wanted.permissions != baseline.permissions =>
            {
                error
            }
            answer => return answer,
        };
        self.provider
            .installation_token(baseline)
            .await
            .and(Err(refusal))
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
