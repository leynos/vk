//! Regression tests for the Whitaker lint wiring in the Makefile and CI.
//!
//! The suite runs through `make lint`, so these tests read the Makefile and the
//! pull-request workflow as text and refuse a change that drops Whitaker from
//! the lint gate, weakens its invocation, or installs it after the step that
//! needs it. They check shape, not the approved revision's value: concordat's
//! QG-002 owns which `install-whitaker` revision is acceptable.

use cap_std::ambient_authority;
use cap_std::fs::Dir;

/// Read a repository file as text.
fn read(path: &str) -> Result<String, String> {
    let root = Dir::open_ambient_dir(env!("CARGO_MANIFEST_DIR"), ambient_authority())
        .map_err(|error| format!("open the repository root: {error}"))?;
    root.read_to_string(path)
        .map_err(|error| format!("read {path}: {error}"))
}

/// Return the text of a Make rule: its header line and its recipe lines.
fn rule<'a>(makefile: &'a str, target: &str) -> Result<Vec<&'a str>, String> {
    let header = format!("{target}:");
    let mut lines = makefile
        .lines()
        .skip_while(|line| !line.starts_with(&header));
    let first = lines
        .next()
        .ok_or_else(|| format!("the Makefile has no `{target}` rule"))?;
    let recipe = lines.take_while(|line| line.starts_with('\t') || line.is_empty());
    Ok(std::iter::once(first).chain(recipe).collect())
}

#[test]
fn lint_runs_both_the_clippy_and_the_whitaker_targets() {
    let makefile = read("Makefile").expect("prepare the test fixture");
    let lint = rule(&makefile, "lint").expect("prepare the test fixture");
    let header = lint.first().copied().unwrap_or_default();

    assert!(
        header.contains("lint-clippy"),
        "lint must run lint-clippy: {header}"
    );
    assert!(
        header.contains("lint-whitaker"),
        "lint must run lint-whitaker: {header}"
    );
}

#[test]
fn ci_installs_whitaker_before_the_main_lint_step() {
    let workflow = read(".github/workflows/coverage.yml").expect("prepare the test fixture");
    let (before, after) = workflow
        .split_once("leynos/shared-actions/.github/actions/install-whitaker@")
        .expect("CI does not install Whitaker");
    let pin: String = after.chars().take(40).collect();
    let next = after.chars().nth(40);
    assert!(
        pin.len() == 40
            && pin.chars().all(|c| c.is_ascii_hexdigit())
            && next.is_none_or(|c| !c.is_ascii_hexdigit()),
        "install-whitaker is not pinned to a full commit SHA: {pin}"
    );
    let lint = workflow
        .find("run: make lint\n")
        .expect("CI has no `make lint` step");
    assert!(
        before.len() < lint,
        "Whitaker must be installed before `make lint`"
    );
}

#[test]
fn the_feature_job_lints_with_clippy_alone() {
    let workflow = read(".github/workflows/coverage.yml").expect("prepare the test fixture");
    let feature = workflow
        .lines()
        .find(|line| {
            line.contains("--features unstable-rest-resolve") && line.contains("make lint")
        })
        .expect("no step lints the feature");

    assert!(
        feature.contains("make lint-clippy"),
        "feature lint must be lint-clippy: {feature}"
    );
    assert!(
        !feature.contains("make lint CLIPPY_FLAGS"),
        "feature lint would repeat Whitaker: {feature}"
    );
}
