//! Exercise the production validated-endpoint compile-time boundary.

#[path = "endpoint_support/mod.rs"]
mod client;
pub use client::VkError;

fn main() {
    let _ = client::builder::build_graphql_client("", None, "https://example.org/graphql");
}
