//! Declarative merge semantics for the application's configuration types.
//!
//! These tests exercise `PrArgs::merge_from_layers`, the engine the global
//! loader uses, against the fields the application actually declares. They pin
//! the v0.12.0 rules for append-vector ordering, null resets, Serde alias
//! supersession, and duplicate spellings within one layer.

use ortho_config::{MergeComposer, MergeLayer};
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

#[test]
fn a_higher_canonical_spelling_replaces_a_lower_alias_value() {
    let mut composer = MergeComposer::new();
    composer.push_layer(file_layer(json!({"include_outdated": true})));
    composer.push_environment(json!({"show_outdated": false}));

    let merged = merge_pr(composer);

    assert!(
        !merged.show_outdated,
        "the higher canonical spelling must supersede the lower alias",
    );
}

#[test]
fn a_higher_alias_spelling_replaces_a_lower_canonical_value() {
    let mut composer = MergeComposer::new();
    composer.push_layer(file_layer(json!({"show_outdated": true})));
    composer.push_environment(json!({"include_outdated": false}));

    let merged = merge_pr(composer);

    assert!(
        !merged.show_outdated,
        "the higher alias spelling must supersede the lower canonical value",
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
