//! UI tests for compile-time GraphQL and configuration contracts.

#[test]
fn rejects_unknown_graphql_fields() {
    trybuild::TestCases::new().compile_fail("tests/ui/invalid_issue_field.rs");
}

#[test]
fn rejects_missing_required_schema() {
    trybuild::TestCases::new().compile_fail("tests/ui/missing_required_schema.rs");
}

#[test]
fn rejects_unmapped_reply_failure_classes() {
    trybuild::TestCases::new().compile_fail("tests/ui/unmapped_reply_failure.rs");
}
