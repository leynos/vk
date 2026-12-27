//! Contract for the package lint baseline and VK's deliberate cfg boundary.
//!
//! Parse the manifest so a commented-out or weakened rule cannot satisfy the
//! contract. The canonical lint gate still checks the source code itself.

use rstest::rstest;

#[rstest]
#[case::allow_attributes("clippy", "allow_attributes", "deny")]
#[case::print_stdout("clippy", "print_stdout", "deny")]
#[case::print_stderr("clippy", "print_stderr", "deny")]
#[case::expect_used("clippy", "expect_used", "deny")]
#[case::panic_in_result_fn("clippy", "panic_in_result_fn", "deny")]
#[case::unreachable("clippy", "unreachable", "deny")]
#[case::let_underscore_must_use("clippy", "let_underscore_must_use", "deny")]
#[case::self_named_module_files("clippy", "self_named_module_files", "deny")]
#[case::shadow_reuse("clippy", "shadow_reuse", "deny")]
#[case::shadow_same("clippy", "shadow_same", "deny")]
#[case::shadow_unrelated("clippy", "shadow_unrelated", "deny")]
#[case::str_to_string("clippy", "str_to_string", "deny")]
#[case::unneeded_field_pattern("clippy", "unneeded_field_pattern", "deny")]
#[case::missing_const_for_fn("clippy", "missing_const_for_fn", "deny")]
#[case::disallowed_methods("clippy", "disallowed_methods", "deny")]
#[case::missing_assert_message("clippy", "missing_assert_message", "deny")]
#[case::private_docs("clippy", "missing_docs_in_private_items", "deny")]
#[case::unknown_lints("rust", "unknown_lints", "deny")]
#[case::renamed_lints("rust", "renamed_and_removed_lints", "deny")]
#[case::unsafe_code("rust", "unsafe_code", "forbid")]
#[case::missing_docs("rust", "missing_docs", "deny")]
#[case::crate_docs("rustdoc", "missing_crate_level_docs", "deny")]
#[case::broken_links("rustdoc", "broken_intra_doc_links", "deny")]
#[case::private_links("rustdoc", "private_intra_doc_links", "deny")]
#[case::bare_urls("rustdoc", "bare_urls", "deny")]
#[case::html_tags("rustdoc", "invalid_html_tags", "deny")]
#[case::codeblock_attributes("rustdoc", "invalid_codeblock_attributes", "deny")]
#[case::backticks("rustdoc", "unescaped_backticks", "deny")]
fn required_lint_keeps_its_level(#[case] table: &str, #[case] lint: &str, #[case] expected: &str) {
    let manifest: toml::Table =
        toml::from_str(include_str!("../Cargo.toml")).expect("the package manifest is valid TOML");
    let actual = manifest
        .get("lints")
        .and_then(|lints| lints.get(table))
        .and_then(|lints| lints.get(lint))
        .and_then(toml::Value::as_str);
    assert_eq!(
        actual,
        Some(expected),
        "[lints.{table}] must set `{lint}` to `{expected}`"
    );
}

#[test]
fn unexpected_cfgs_covers_only_vks_tool_conditions() {
    let manifest: toml::Table =
        toml::from_str(include_str!("../Cargo.toml")).expect("the package manifest is valid TOML");
    let cfg = manifest
        .get("lints")
        .and_then(|lints| lints.get("rust"))
        .and_then(|lints| lints.get("unexpected_cfgs"))
        .expect("unexpected cfgs policy exists");
    assert_eq!(
        cfg.get("level").and_then(toml::Value::as_str),
        Some("deny"),
        "unknown cfgs must fail the lint gate"
    );
    let conditions = cfg
        .get("check-cfg")
        .and_then(toml::Value::as_array)
        .expect("tool cfg conditions exist");
    let names: Vec<_> = conditions.iter().filter_map(toml::Value::as_str).collect();
    assert_eq!(
        names,
        ["cfg(kani)", "cfg(dylint_lib, values(any()))"],
        "only VK's two tool cfgs should be declared"
    );
}
