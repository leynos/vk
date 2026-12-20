//! Reply to GitHub comments through a verified dedicated identity.

mod api;
mod core;
pub(crate) mod entry;
mod host_config;
mod outcome;
mod reference;
mod runtime;
mod service;

pub(crate) use api::ReplyHttpApi;
pub(crate) use core::{Comment, ComposeOptions, compose_message, valid_login, validate_body};
pub(crate) use entry::output::ReplyResult;
pub(crate) use outcome::Failure;
pub(crate) use reference::{CommentKind, Reference, parse_reference};
pub(crate) use service::{RunInput, run};

#[cfg(test)]
mod tests;
