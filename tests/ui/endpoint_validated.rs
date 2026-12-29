//! Exercise the production validated-endpoint compile-time boundary.

#[path = "endpoint_support/mod.rs"]
mod client;
pub use client::VkError;

fn main() -> Result<(), VkError> {
    let endpoint = client::Endpoint::new("https://example.org/graphql")?;
    let _ = client::builder::build_graphql_client("", None, &endpoint)?;
    Ok(())
}
