//! Declarative merge semantics for the application's configuration types.
//!
//! These tests exercise `PrArgs::merge_from_layers`, the engine the global
//! loader uses, against the fields the application actually declares. They pin
//! the v0.12.0 rules for append-vector ordering, null resets, Serde alias
//! supersession, and duplicate spellings within one layer.

use ortho_config::{MergeComposer, MergeLayer};
use rstest::rstest;
use serde_json::{Value, json};
use std::borrow::Cow;
use vk::cli_args::PrArgs;

/// Build a configuration-file layer carrying `value`.
fn file_layer(value: Value) -> MergeLayer<'static> {
    MergeLayer::file(Cow::Owned(value), None)
}

/// Merge `composer` into `PrArgs` using the declarative engine.
fn merge_pr(composer: MergeComposer) -> PrArgs {
    PrArgs::merge_from_layers(composer.layers()).expect("merge PR configuration layers")
}

#[test]
fn an_append_vector_lists_lower_layers_first() {
    let mut composer = MergeComposer::new();
    composer.push_layer(file_layer(json!({"files": ["file.txt"]})));
    composer.push_environment(json!({"files": ["env.txt"]}));

    let merged = merge_pr(composer);

    assert_eq!(
        merged.files,
        vec!["file.txt", "env.txt"],
        "an append vector must place lower-layer elements first",
    );
}

#[test]
fn a_null_higher_layer_resets_an_append_vector() {
    let mut composer = MergeComposer::new();
    composer.push_layer(file_layer(json!({"files": ["file.txt"]})));
    composer.push_environment(json!({"files": null}));

    let merged = merge_pr(composer);

    assert!(
        merged.files.is_empty(),
        "a null higher layer must clear the accumulated vector: {:?}",
        merged.files,
    );
}

#[rstest]
#[case::canonical_over_alias_false(json!({"include_outdated": true}), json!({"show_outdated": false}), false)]
#[case::canonical_over_alias_true(json!({"include_outdated": false}), json!({"show_outdated": true}), true)]
#[case::alias_over_canonical_false(json!({"show_outdated": true}), json!({"include_outdated": false}), false)]
#[case::alias_over_canonical_true(json!({"show_outdated": false}), json!({"include_outdated": true}), true)]
fn a_higher_spelling_supersedes_a_lower_spelling(
    #[case] lower: Value,
    #[case] higher: Value,
    #[case] expected: bool,
) {
    let mut composer = MergeComposer::new();
    composer.push_layer(file_layer(lower));
    composer.push_environment(higher);

    let merged = merge_pr(composer);

    assert_eq!(
        merged.show_outdated, expected,
        "the higher spelling must determine the merged value",
    );
}

#[test]
fn both_spellings_in_one_layer_are_rejected() {
    let mut composer = MergeComposer::new();
    composer.push_layer(file_layer(
        json!({"show_outdated": true, "include_outdated": false}),
    ));

    let err = PrArgs::merge_from_layers(composer.layers())
        .expect_err("duplicate spellings in one layer must be rejected");
    let rendered = format!("{err}");

    assert!(
        rendered.contains("duplicate"),
        "the diagnostic must name the duplicate field: {rendered}",
    );
}
