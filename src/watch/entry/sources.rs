//! Assemble the reader after authentication, sharing one budget with the listener.
use crate::watch::{
    api::{ApiClient, RequestCounts},
    auth::TokenProvider,
    budget::Budget,
    clock::Clock,
    host_config::HostConfig,
    http::HttpPort,
    plan::WatchPlan,
    policy::RequiredSnapshots,
    reducer::FetchFailure,
    snapshot::{GraphqlSnapshots, RunSnapshots, Snapshot, SnapshotSource, Tokens},
    target::Target,
};

/// Invocation-scoped resources for the watch adapters.
pub(crate) struct Sources<'a, H> {
    /// Transport used for every read.
    pub(crate) http: &'a H,
    /// Trusted API origin.
    pub(crate) host: &'a HostConfig,
    /// Invocation request totals.
    pub(crate) counts: &'a RequestCounts,
    /// Shared host request allowance.
    pub(crate) budget: &'a dyn Budget,
}

/// Concrete readers remain private to composition.
enum Reader<'a, H, C, P> {
    /// All observed checks.
    All(GraphqlSnapshots<'a, H, C, P>),
    /// Checks selected by branch policy.
    Required(RequiredSnapshots<'a, GraphqlSnapshots<'a, H, C, P>, H, C, P>),
    /// One workflow run and its jobs.
    Run(RunSnapshots<'a, H, C, P>),
}

impl<H: HttpPort, C: Clock, P: TokenProvider> SnapshotSource for Reader<'_, H, C, P> {
    async fn fetch(&self) -> Result<Snapshot, FetchFailure> {
        match self {
            Self::All(reader) => reader.fetch().await,
            Self::Required(reader) => reader.fetch().await,
            Self::Run(reader) => reader.fetch().await,
        }
    }
}

impl<H: HttpPort> Sources<'_, H> {
    /// Share counters and budget with the stream listener.
    pub(crate) fn api(&self) -> ApiClient<'_, H> {
        ApiClient::new(self.http, &self.host.api_origin, self.counts, self.budget)
    }

    /// Select the snapshot source once for the authenticated watch.
    pub(crate) fn reader<'a, C: Clock, P: TokenProvider>(
        &'a self,
        plan: &'a WatchPlan,
        clock: &'a C,
        tokens: &'a Tokens<'a, C, P>,
    ) -> impl SnapshotSource + 'a {
        match &plan.target {
            Target::PullRequest(target) => {
                let observed = GraphqlSnapshots {
                    target,
                    api: self.api(),
                    counts: self.counts,
                    clock,
                    tokens,
                };
                if plan.is_required_selection {
                    Reader::Required(RequiredSnapshots::new(observed, target, self.api(), tokens))
                } else {
                    Reader::All(observed)
                }
            }
            Target::Run(target) => {
                Reader::Run(RunSnapshots::new(target, self.api(), clock, tokens))
            }
        }
    }
}
