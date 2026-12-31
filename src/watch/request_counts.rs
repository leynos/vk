//! Count admitted REST and GraphQL requests and reported points per invocation.
//! api.rs owns `RequestCounts` and exposes these counters in diagnostics and
//! results. These invocation counters never feed the shared quota ledger.
use std::cell::Cell;

/// Requests issued by one invocation, by API family.
#[derive(Debug, Default)]
pub(crate) struct RequestCounts {
    /// REST requests, including authentication.
    rest: Cell<u32>,
    /// GraphQL requests.
    graphql: Cell<u32>,
    /// GraphQL points GitHub reported charging.
    graphql_points: Cell<u32>,
}

impl RequestCounts {
    /// Count an admitted request in its own quota family.
    pub(super) fn admit(&self, family: super::Family) {
        let counter = match family {
            super::Family::Rest => &self.rest,
            super::Family::Graphql => &self.graphql,
        };
        counter.set(counter.get().saturating_add(1));
    }

    /// REST requests so far.
    pub(crate) fn rest(&self) -> u32 {
        self.rest.get()
    }

    /// GraphQL requests so far.
    pub(crate) fn graphql(&self) -> u32 {
        self.graphql.get()
    }

    /// GraphQL points charged so far.
    pub(crate) fn graphql_points(&self) -> u32 {
        self.graphql_points.get()
    }

    /// Record the point cost GitHub reported for one GraphQL request.
    pub(crate) fn charge_graphql_points(&self, points: u32) {
        self.graphql_points
            .set(self.graphql_points.get().saturating_add(points));
    }
}
