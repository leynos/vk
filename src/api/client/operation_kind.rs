//! Decide whether a generated GraphQL operation is safe to retry as a read.
//!
//! The wire method is always POST, so it cannot distinguish queries from
//! mutations. Unknown or malformed documents take the single-attempt path.

use graphql_parser::query::{Definition, OperationDefinition, parse_query};
use serde_json::Value;

/// Return whether the named operation is exactly one parsed GraphQL query.
///
/// For example, a document containing fragments before `query Read` is a read
/// when `operation` is `Read`, while `mutation Write` is never retryable.
pub(super) fn is_read_query(payload: &Value, operation: &str) -> bool {
    let Some(document) = payload.get("query").and_then(Value::as_str) else {
        return false;
    };
    let Ok(parsed) = parse_query::<&str>(document) else {
        return false;
    };
    let mut selected = parsed.definitions.iter().filter_map(|definition| {
        let Definition::Operation(candidate) = definition else {
            return None;
        };
        match candidate {
            OperationDefinition::Query(query) if query.name == Some(operation) => Some(true),
            OperationDefinition::Mutation(mutation) if mutation.name == Some(operation) => {
                Some(false)
            }
            OperationDefinition::Subscription(subscription)
                if subscription.name == Some(operation) =>
            {
                Some(false)
            }
            _ => None,
        }
    });
    matches!((selected.next(), selected.next()), (Some(true), None))
}

#[cfg(test)]
mod tests {
    //! Operation-kind tests cover fragments, literals, and default-deny cases.

    use super::is_read_query;
    use rstest::rstest;

    #[rstest]
    #[case::named_query("query Read { viewer { login } }", "Read", true)]
    #[case::leading_fragment(
        "fragment F on User { login } query Read { viewer { ...F } }",
        "Read",
        true
    )]
    #[case::mutation(
        "mutation Write { resolveReviewThread(input: {}) { __typename } }",
        "Write",
        false
    )]
    #[case::literal(
        "query Read { repository(name: \"mutation\", owner: \"o\") { id } }",
        "Read",
        true
    )]
    #[case::wrong_name("query Read { viewer { login } }", "Other", false)]
    #[case::malformed("query Read {", "Read", false)]
    fn identifies_only_the_named_query(
        #[case] document: &str,
        #[case] operation: &str,
        #[case] expected: bool,
    ) {
        let payload = serde_json::json!({"query": document});
        assert_eq!(
            is_read_query(&payload, operation),
            expected,
            "wrong retry safety for {operation} in {document}"
        );
    }
}
