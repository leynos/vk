//! Shared GitHub App credentials, host configuration, and request accounting.
//!
//! Commands that authenticate as the GitHub App share one host configuration
//! file, one private-key loader, and one request ledger. Keeping those pieces
//! outside [`crate::watch`] lets `pr`, `issue`, and `resolve` reuse the same
//! trust boundary and allowance without depending on watch diagnostics or
//! stream policy.

pub(crate) mod api;
pub(crate) mod auth;
pub(crate) mod budget;
pub(crate) mod clock;
pub(crate) mod graphql;
pub(crate) mod graphql_diagnostics;
pub(crate) mod host_config;
pub(crate) mod http;
pub(crate) mod permissions;
pub(crate) mod telemetry;
