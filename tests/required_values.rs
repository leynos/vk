//! Contract tests for derived required-value diagnostics.
//!
//! The application has no typed loader whose required field can be absent
//! after merging, so this probe pins the upstream v0.12.0 contract through the
//! same derives the application uses. It checks the error variant, the
//! declaration-order paths, and the supply routes offered to the user.

use clap::Parser;
use ortho_config::{MergeComposer, OrthoConfig};
use serde::{Deserialize, Serialize};

/// A configuration type with two required fields and no defaults.
#[derive(Parser, Deserialize, Serialize, OrthoConfig, Default, Debug)]
#[command(name = "probe")]
#[ortho_config(prefix = "VK_PROBE")]
struct RequiredProbe {
    /// First required value, declared first so it must lead the report.
    #[arg(long)]
    alpha: String,
    /// Second required value, declared second so it must follow `alpha`.
    #[arg(long)]
    beta: String,
}

#[test]
fn missing_required_values_are_reported_in_declaration_order() {
    let composer = MergeComposer::new();

    let err = RequiredProbe::merge_from_layers(composer.layers())
        .expect_err("absent required values must fail the merge");
    let rendered = format!("{err}");

    assert!(
        matches!(
            err.as_ref(),
            ortho_config::OrthoError::MissingRequiredValues(_)
        ),
        "expected MissingRequiredValues, got: {rendered}",
    );
    let alpha = rendered
        .find("`alpha`")
        .expect("the report must name the first required value");
    let beta = rendered
        .find("`beta`")
        .expect("the report must name the second required value");
    assert!(
        alpha < beta,
        "required values must be listed in declaration order: {rendered}",
    );
    assert!(
        rendered.contains("VK_PROBE_ALPHA"),
        "the report must offer the environment route: {rendered}",
    );
    assert!(
        rendered.contains("--alpha"),
        "the report must offer the command-line route: {rendered}",
    );
}
