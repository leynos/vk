//! Stand-alone CI observation for the `watch` sub-command.
//!
//! `vk watch` observes continuous-integration evidence for one pull request
//! revision and reports a verdict with a documented exit code. The design
//! lives in `docs/vk-watch-design.md`. Policy is kept apart from adapters:
//! the modules that validate input, classify outcomes, and build documents
//! are pure, and only [`run`] composes them with the process's streams.

mod api;
mod auth;
mod budget;
mod clock;
pub(crate) mod diagnostic;
pub(crate) mod duration;
pub(crate) mod early_mode;
mod entry;
mod host_config;
mod http;
mod observe;
mod outcome;
pub(crate) mod output;
pub(crate) mod plan;
mod policy;
mod reducer;
pub(crate) mod sanitize;
mod session;
mod snapshot;
mod stream;
pub(crate) mod target;
mod verdict;

pub(crate) use entry::{Invocation, Streams, parse_failure_exit, run, startup_failure_exit};
