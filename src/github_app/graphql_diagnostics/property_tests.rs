//! Check status ranges and GraphQL error precedence over generated inputs.

use proptest::prelude::*;
use serde_json::{Value, json};

use super::{AppRequestCause, cause_from_status, classify_graphql_errors, is_transient_status};

/// Construct one error using independent type, message, and malformed shapes.
fn error_for(kind: u8) -> Value {
    match kind {
        1 => json!({"message": "Could not resolve to a Repository"}),
        2 => json!({"type": "FORBIDDEN"}),
        3 => json!({"message": "Rate limit exceeded"}),
        4 => Value::Null,
        _ => json!({"type": "OTHER", "message": "opaque failure"}),
    }
}

proptest! {
    #[test]
    fn server_status_range_is_the_only_transient_range(status in any::<u16>()) {
        let is_server_error = (500..=599).contains(&status);
        let expected = match status {
            401 => AppRequestCause::Unauthorized,
            403 => AppRequestCause::PermissionDenied,
            404 => AppRequestCause::NotFound,
            429 => AppRequestCause::RateLimited,
            500..=599 => AppRequestCause::ServerError(status),
            _ => AppRequestCause::HttpStatus(status),
        };
        prop_assert_eq!(is_transient_status(status), is_server_error, "status {}", status);
        prop_assert_eq!(cause_from_status(status), expected, "status {}", status);
    }

    #[test]
    fn graphql_error_precedence_is_order_independent(kinds in prop::collection::vec(0u8..=4, 0..24)) {
        let errors: Vec<_> = kinds.iter().copied().map(error_for).collect();
        let expected = if kinds.contains(&3) {
            AppRequestCause::RateLimited
        } else if kinds.contains(&2) {
            AppRequestCause::PermissionDenied
        } else if kinds.contains(&1) {
            AppRequestCause::NotFound
        } else {
            AppRequestCause::GraphqlErrors(kinds.len())
        };
        prop_assert_eq!(classify_graphql_errors(&errors), expected, "error kinds {:?}", kinds);
    }
}
