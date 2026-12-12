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
use super::budget::{Budget, StreamCapability};
use super::clock::Clock;
use super::diagnostic::{Diagnostic, DiagnosticClass};
use super::host_config::HostConfig;
use super::http::{HttpPort, StreamPort};
use super::observe::{Feeds, Hints, Limits, NoHints, Observation, observe};
use super::outcome::stop_diagnostic;
use super::output::human::{
    HumanProgress, NoProgress, Style, Summary, write_header, write_summary,
};
use super::output::result::{Provenance, ResultDocument};
use super::output::stream::{StreamContext, StreamProgress};
use super::plan::{OutputMode, WatchPlan};
use super::policy::RequiredSnapshots;
use super::reducer::{Outcome, StreamPolicy, Transport, Verdict};
use super::snapshot::{GraphqlSnapshots, RunSnapshots, Snapshot, SnapshotSource, Tokens};
use super::stream::{self, Listener};
use super::target::Target;
use crate::cli_args::TransportPolicy;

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
    /// Request allowance shared with other processes on this host.
    pub(crate) budget: &'a dyn Budget,
    /// What this host knows about event streams.
    pub(crate) capability: &'a dyn StreamCapability,
    /// Output framing.
    pub(crate) mode: OutputMode,
    /// Decoration of the human transcript.
    pub(crate) style: Style,
}

impl<H: HttpPort + StreamPort, C: Clock, P: TokenProvider> Session<'_, H, C, P> {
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
        let (observation, sequence) = self
            .observe_target(credential, Reporting { cancel, stdout })
            .await;
        match observation.outcome {
            Outcome::Completed { verdict, snapshot } => {
                let completed = Completed {
                    verdict,
                    snapshot: &snapshot,
                    installation_id,
                    sequence,
                    transport: observation.transport,
                    reconnects: observation.reconnects,
                };
                self.write_result(&completed, stdout)
                    .map_err(|error| undelivered(&error))?;
                Ok(verdict.exit_code())
            }
            Outcome::Stopped(stop) => Err(stop_diagnostic(stop)),
        }
    }

    /// Observe the plan's target with the reader its kind needs.
    async fn observe_target<F>(
        &self,
        credential: InstallationCredential,
        reporting: Reporting<'_, F>,
    ) -> (Observation, Option<u64>)
    where
        F: Future<Output = ()>,
    {
        let tokens = Tokens {
            clock: self.clock,
            provider: self.provider,
            scope: self.plan.token_scope(),
            credential: RefCell::new(credential),
        };
        match &self.plan.target {
            Target::PullRequest(target) => {
                let observed = GraphqlSnapshots {
                    target,
                    api: self.api(),
                    counts: self.counts,
                    clock: self.clock,
                    tokens: &tokens,
                };
                if !self.plan.is_required_selection {
                    return self.watch_pull_request(&observed, &tokens, reporting).await;
                }
                let required = RequiredSnapshots::new(observed, target, self.api(), &tokens);
                self.watch_pull_request(&required, &tokens, reporting).await
            }
            Target::Run(target) => {
                let source = RunSnapshots {
                    target,
                    api: self.api(),
                    clock: self.clock,
                    tokens: &tokens,
                };
                self.observe_reporting(&source, &mut NoHints, reporting)
                    .await
            }
        }
    }

    /// A request builder for this invocation's host, counters and budget.
    fn api(&self) -> ApiClient<'_, H> {
        ApiClient::new(self.http, &self.host.api_origin, self.counts, self.budget)
    }

    /// Observe a pull request through `source`, listening for events beside
    /// it unless the plan polls.
    async fn watch_pull_request<S, F>(
        &self,
        source: &S,
        tokens: &Tokens<'_, C, P>,
        reporting: Reporting<'_, F>,
    ) -> (Observation, Option<u64>)
    where
        S: SnapshotSource,
        F: Future<Output = ()>,
    {
        if self.stream_policy() == StreamPolicy::Off {
            return self
                .observe_reporting(source, &mut NoHints, reporting)
                .await;
        }
        let listener = Listener {
            api: self.api(),
            tokens,
            clock: self.clock,
            capability: self.capability,
            installation_id: tokens.credential.borrow().installation_id,
            resource_url: self.plan.target.url(),
        };
        let (signals, mut hints) = stream::connection();
        let observing = self.observe_reporting(source, &mut hints, reporting);
        stream::beside(observing, listener.run(signals)).await
    }

    /// Whether this observation uses an event stream.
    ///
    /// Only a pull request has one. A run is always polled, and asking for
    /// a stream on one is refused before the session starts.
    fn stream_policy(&self) -> StreamPolicy {
        match (&self.plan.target, self.plan.transport) {
            (Target::Run(_), _) | (_, TransportPolicy::Poll) => StreamPolicy::Off,
            (Target::PullRequest(_), TransportPolicy::Auto) => StreamPolicy::Preferred,
            (Target::PullRequest(_), TransportPolicy::Sse) => StreamPolicy::Required,
        }
    }

    /// Bounds of this observation.
    fn limits(&self) -> Limits {
        Limits {
            head_policy: self.plan.head_policy.clone(),
            expected_attempt: self.plan.expected_attempt(),
            stream: self.stream_policy(),
            deadline: self.plan.timeout,
            poll_min: self.host.poll_min,
            poll_max: self.host.poll_max,
        }
    }

    /// Observe, reporting progress in the session's framing.
    ///
    /// Returns the outcome and, for a progress stream, the sequence number
    /// its terminal result record must carry.
    async fn observe_reporting<S, G, F>(
        &self,
        source: &S,
        hints: &mut G,
        reporting: Reporting<'_, F>,
    ) -> (Observation, Option<u64>)
    where
        S: SnapshotSource,
        G: Hints,
        F: Future<Output = ()>,
    {
        let Reporting { cancel, stdout } = reporting;
        let limits = self.limits();
        let feeds = Feeds {
            source,
            hints,
            clock: self.clock,
        };
        if self.mode == OutputMode::Human {
            let mut sink = HumanProgress::new(stdout);
            let outcome = observe(limits, feeds, cancel, &mut sink).await;
            return (outcome, None);
        }
        if !self.plan.is_stream {
            let outcome = observe(limits, feeds, cancel, &mut NoProgress).await;
            return (outcome, None);
        }
        let target_url = self.plan.target.url();
        let context = StreamContext {
            target_kind: self.plan.target.kind(),
            target_url: &target_url,
            limit: self.display_limit(),
            now: || self.clock.now(),
        };
        let mut sink = StreamProgress::new(stdout, context);
        let outcome = observe(limits, feeds, cancel, &mut sink).await;
        (outcome, Some(sink.next_sequence()))
    }

    /// Most check records shown in any one place.
    fn display_limit(&self) -> usize {
        usize::try_from(self.plan.limit).unwrap_or(usize::MAX)
    }

    /// Write the result of a completed observation in the session's framing.
    fn write_result(&self, completed: &Completed<'_>, stdout: &mut dyn Write) -> io::Result<()> {
        let limit = self.display_limit();
        let Completed {
            verdict,
            snapshot,
            installation_id,
            sequence,
            transport,
            reconnects,
        } = *completed;
        match self.mode {
            OutputMode::Json => {
                let provenance = Provenance {
                    target: &self.plan.target,
                    app_id: &self.host.app_id,
                    installation_id,
                    requests: self.counts,
                    limit,
                    transport,
                    reconnects,
                    is_required: self.plan.is_required_selection,
                };
                let document = ResultDocument::new(verdict, snapshot, &provenance);
                let document = match sequence {
                    Some(sequence) => document.in_stream(sequence),
                    None => document,
                };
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
                    is_required: self.plan.is_required_selection,
                };
                write_summary(stdout, &summary)
            }
        }
    }
}

/// Where an observation answers to: the caller's cancellation signal and
/// the stream its progress and result are written to.
struct Reporting<'a, F> {
    /// Resolves when the caller cancels.
    cancel: Pin<&'a mut F>,
    /// Standard output.
    stdout: &'a mut dyn Write,
}

/// A verified verdict and what is needed to write it.
#[derive(Clone, Copy)]
struct Completed<'a> {
    /// The verdict.
    verdict: Verdict,
    /// Snapshot the verdict rests on.
    snapshot: &'a Snapshot,
    /// Installation that issued the token.
    installation_id: u64,
    /// Sequence number of the result in a progress stream, if there is one.
    sequence: Option<u64>,
    /// Transport in use when the verdict was reached.
    transport: Transport,
    /// Times the event stream was attached again.
    reconnects: u32,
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

mod starting;

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
