//! Shared CLI types and terminal presentation for the VK executable and its consumers.
//!
//! The executable owns command dispatch and process effects. Consumers of this
//! library parse the same argument types as the executable.

pub mod banners;
mod bool_predicates;
pub mod cli_args;
pub mod html;
pub mod icons;

pub use cli_args::{GlobalArgs, IssueArgs, PrArgs};
