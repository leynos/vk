//! UI tests for compile-time GraphQL and configuration contracts.

#[test]
fn rejects_unknown_graphql_fields() {
    trybuild::TestCases::new().compile_fail("tests/ui/invalid_issue_field.rs");
}

#[test]
fn rejects_missing_required_schema() {
    trybuild::TestCases::new().compile_fail("tests/ui/missing_required_schema.rs");
}

/// Reject implicit endpoint conversion and raw destinations at the real builder.
#[test]
fn requires_validated_endpoints() {
    let cases = trybuild::TestCases::new();
    cases.pass("tests/ui/endpoint_validated.rs");
    cases.compile_fail("tests/ui/endpoint_infallible.rs");
    cases.compile_fail("tests/ui/endpoint_raw_builder.rs");
}
