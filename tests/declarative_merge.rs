//! Declarative merge semantics for the application's configuration types.
//!
//! These tests exercise `PrArgs::merge_from_layers`, the engine the global
//! loader uses, against the fields the application actually declares. They pin
//! the v0.12.0 rules for append-vector ordering, null resets, Serde alias
//! supersession, and duplicate spellings within one layer. Generated property
//! cases cover arbitrary layer counts and element sequences; the `rstest`
//! tables pin the finite spellings.

use ortho_config::{MergeComposer, MergeLayer};
use proptest::prelude::*;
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

proptest! {
    #[test]
    fn merged_files_concatenate_after_the_last_null(
        layers in prop::collection::vec(
            prop::option::of(prop::collection::vec("[a-z]{1,6}", 0..4)),
            0..8,
        )
    ) {
        let mut composer = MergeComposer::new();
        for files in &layers {
            let value = files.as_ref().map_or_else(
                || json!({"files": null}),
                |patterns| json!({"files": patterns}),
            );
            composer.push_layer(file_layer(value));
        }

        let start = layers
            .iter()
            .rposition(Option::is_none)
            .map_or(0, |index| index + 1);
        let expected: Vec<String> = layers
            .get(start..)
            .unwrap_or_default()
            .iter()
            .flat_map(|layer| layer.iter().flatten().cloned())
            .collect();

        prop_assert_eq!(merge_pr(composer).files, expected);
    }

    #[test]
    fn the_last_alias_supplied_determines_show_outdated(
        layers in prop::collection::vec(
            prop::option::of((any::<bool>(), any::<bool>())),
            0..8,
        )
    ) {
        let mut composer = MergeComposer::new();
        for layer in &layers {
            let value = match layer {
                Some((value, alias)) => {
                    let key = if *alias { "include_outdated" } else { "show_outdated" };
                    let mut object = serde_json::Map::new();
                    object.insert(key.to_owned(), Value::Bool(*value));
                    Value::Object(object)
                }
                None => json!({}),
            };
            composer.push_layer(file_layer(value));
        }

        let expected = layers
            .iter()
            .rev()
            .find_map(|layer| *layer)
            .is_some_and(|(value, _)| value);

        prop_assert_eq!(merge_pr(composer).show_outdated, expected);
    }
}
