//! One observation session over injected adapters.
//!
//! A session authenticates, observes until the state machine finishes, and
//! writes the result. It owns no global state: the transport, clock, token
//! provider, and cancellation signal are all supplied, so the whole flow is
//! tested without a network, a key, or real time.

use std::cell::RefCell;
use std::future::Future;
use std::io::{self, Write};
use std::pin::Pin;

use super::api::{ApiClient, RequestCounts};
use super::auth::{InstallationCredential, TokenProvider};
use super::clock::Clock;
use super::diagnostic::{Diagnostic, DiagnosticClass};
use super::host_config::HostConfig;
use super::http::HttpPort;
use super::observe::{Limits, observe};
use super::outcome::stop_diagnostic;
use super::output::human::{
    HumanProgress, NoProgress, Style, Summary, write_header, write_summary,
};
use super::output::result::{Provenance, ResultDocument};
use super::plan::{OutputMode, WatchPlan};
use super::reducer::{Blocking, Outcome, Stop, Verdict};
use super::snapshot::{GraphqlSnapshots, Snapshot};

/// Everything one observation needs.
pub(crate) struct Session<'a, H, C, P> {
    /// Validated invocation.
    pub(crate) plan: &'a WatchPlan,
    /// Trusted host settings.
    pub(crate) host: &'a HostConfig,
    /// Transport for watch requests.
    pub(crate) http: &'a H,
    /// Time source; its epoch is the start of the invocation.
    pub(crate) clock: &'a C,
    /// Source of installation tokens.
    pub(crate) provider: &'a P,
    /// Request counters for this invocation.
    pub(crate) counts: &'a RequestCounts,
    /// Output framing.
    pub(crate) mode: OutputMode,
    /// Decoration of the human transcript.
    pub(crate) style: Style,
}

impl<H: HttpPort, C: Clock, P: TokenProvider> Session<'_, H, C, P> {
    /// Observe the target and write the result to `stdout`.
    ///
    /// Returns the exit code of a completed observation.
    ///
    /// # Errors
    ///
    /// Returns the [`Diagnostic`] for any outcome that is not a verified
    /// verdict delivered to `stdout`.
    pub(crate) async fn run<F>(
        &self,
        mut cancel: Pin<&mut F>,
        stdout: &mut dyn Write,
    ) -> Result<u8, Diagnostic>
    where
        F: Future<Output = ()>,
    {
        if self.mode == OutputMode::Human {
            write_header(stdout, &self.plan.target.url()).map_err(|error| undelivered(&error))?;
        }
        let credential = self.authenticate(cancel.as_mut()).await?;
        let installation_id = credential.installation_id;
        let source = GraphqlSnapshots {
            target: &self.plan.target,
            api: ApiClient::new(self.http, &self.host.api_origin, self.counts),
            counts: self.counts,
            clock: self.clock,
            provider: self.provider,
            credential: RefCell::new(credential),
        };
        let limits = Limits {
            expected_head: self
                .plan
                .expected_head
                .as_ref()
                .map(|sha| sha.as_str().to_owned()),
            deadline: self.plan.timeout,
            poll_min: self.host.poll_min,
            poll_max: self.host.poll_max,
        };
        let outcome = match self.mode {
            OutputMode::Human => {
                let mut sink = HumanProgress::new(&mut *stdout);
                observe(limits, &source, self.clock, cancel, &mut sink).await
            }
            OutputMode::Json => observe(limits, &source, self.clock, cancel, &mut NoProgress).await,
        };
        match outcome {
            Outcome::Completed { verdict, snapshot } => {
                self.write_result(verdict, &snapshot, installation_id, stdout)
                    .map_err(|error| undelivered(&error))?;
                Ok(verdict.exit_code())
            }
            Outcome::Stopped(stop) => Err(stop_diagnostic(stop)),
        }
    }

    /// Obtain the first installation token within the deadline.
    async fn authenticate<F>(
        &self,
        cancel: Pin<&mut F>,
    ) -> Result<InstallationCredential, Diagnostic>
    where
        F: Future<Output = ()>,
    {
        let remaining = self.plan.timeout.saturating_sub(self.clock.elapsed());
        tokio::select! {
            biased;
            () = cancel => Err(stop_diagnostic(Stop::Interrupted)),
            result = self.provider.installation_token(&self.plan.target) => {
                result.map_err(Diagnostic::from)
            }
            () = self.clock.sleep(remaining) => Err(stop_diagnostic(Stop::Timeout {
                last: None,
                blocking: Blocking::Starting,
            })),
        }
    }

    /// Write the result of a completed observation in the session's framing.
    fn write_result(
        &self,
        verdict: Verdict,
        snapshot: &Snapshot,
        installation_id: u64,
        stdout: &mut dyn Write,
    ) -> io::Result<()> {
        let limit = usize::try_from(self.plan.limit).unwrap_or(usize::MAX);
        match self.mode {
            OutputMode::Json => {
                let provenance = Provenance {
                    target_url: self.plan.target.url(),
                    app_id: &self.host.app_id,
                    installation_id,
                    requests: self.counts,
                    limit,
                };
                let document = ResultDocument::new(verdict, snapshot, &provenance);
                serde_json::to_writer(&mut *stdout, &document)?;
                stdout.write_all(b"\n")?;
                stdout.flush()
            }
            OutputMode::Human => {
                let summary = Summary {
                    verdict,
                    snapshot,
                    limit,
                    now: self.clock.now(),
                    style: self.style,
                };
                write_summary(stdout, &summary)
            }
        }
    }
}

/// The diagnostic for a verdict that could not be written to stdout.
///
/// A caller that cannot read the result must not see a success exit code.
fn undelivered(error: &io::Error) -> Diagnostic {
    tracing::debug!(kind = ?error.kind(), "could not write to standard output");
    Diagnostic::new(
        DiagnosticClass::ObservationUnavailable,
        "result_not_delivered",
        "the result could not be written to standard output",
    )
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
