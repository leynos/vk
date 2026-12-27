//! Bind missing and incomplete discussion scenarios to executable tests.

use std::cell::RefCell;

use rstest_bdd_macros::scenario;

use super::{Contract, contract};

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr distinguishes an absent discussion"
)]
fn pr_missing(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr does not report an incomplete discussion as missing"
)]
fn pr_incomplete(contract: RefCell<Contract>, case: String) {
    drop((contract, case));
}

#[scenario(
    path = "tests/features/pr.feature",
    name = "pr rejects an incomplete later comment page"
)]
fn pr_paged_incomplete(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve does not mutate an absent discussion"
)]
fn resolve_missing(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve does not mutate after an incomplete search"
)]
fn resolve_incomplete(contract: RefCell<Contract>, case: String) {
    drop((contract, case));
}

#[scenario(
    path = "tests/features/resolve.feature",
    name = "resolve does not replay a failed mutation"
)]
fn resolve_mutation(contract: RefCell<Contract>) {
    drop(contract);
}

#[scenario(
    path = "tests/features/issue.feature",
    name = "issue distinguishes a missing target from an HTTP failure"
)]
fn issue_absent(contract: RefCell<Contract>) {
    drop(contract);
}
