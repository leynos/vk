//! Client integration tests for the protocol transport.

#[cfg(test)]
#[path = "transport_tests.rs"]
pub(in crate::api::client) mod tests;

#[cfg(test)]
#[path = "transport_contract_tests.rs"]
mod contract_tests;
