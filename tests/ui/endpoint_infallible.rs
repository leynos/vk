//! Exercise the production validated-endpoint compile-time boundary.

#[path = "endpoint_support/mod.rs"]
mod client;
pub use client::VkError;

fn main() {
    let _: client::Endpoint = "https://example.org/graphql".into();
    let _: client::Endpoint = String::from("https://example.org/graphql").into();
    let _ = client::Endpoint::from("https://example.org/graphql");
    let _ = client::Endpoint::from(String::from("https://example.org/graphql"));
}
