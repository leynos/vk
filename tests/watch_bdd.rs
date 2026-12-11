//! Behavioural tests for `vk watch`.
//!
//! The scenarios in `tests/features/watch.feature` run the real binary in a
//! sandbox and assert on its exit code and streams.

use std::cell::RefCell;

use rstest::fixture;
use rstest_bdd_macros::{given, scenario, then, when};

#[path = "support/watch/mod.rs"]
mod watch_support;
use watch_support::{PR_URL, WatchRun, WatchSandbox, field};

/// Mutable state shared by the steps of one scenario.
struct World {
    /// Sandbox the binary runs in.
    sandbox: WatchSandbox,
    /// Result of the most recent invocation.
    run: Option<WatchRun>,
}

impl World {
    /// Run `vk` with whitespace-separated `arguments`.
    fn invoke(&mut self, arguments: &[&str]) {
        self.run = Some(self.sandbox.run(arguments));
    }

    /// The most recent invocation.
    fn last_run(&self) -> &WatchRun {
        self.run.as_ref().expect("a When step ran vk first")
    }
}

#[fixture]
fn world() -> RefCell<World> {
    RefCell::new(World {
        sandbox: WatchSandbox::new(),
        run: None,
    })
}

#[given("the environment variable {name:string} is {value:string}")]
fn environment_variable(world: &RefCell<World>, name: &str, value: &str) {
    world.borrow_mut().sandbox.set_env(name, value);
}

#[when("I run vk watch with {options:string}")]
fn run_watch(world: &RefCell<World>, options: &str) {
    let arguments: Vec<&str> = ["watch", PR_URL]
        .into_iter()
        .chain(options.split_whitespace())
        .collect();
    world.borrow_mut().invoke(&arguments);
}

#[when("I run vk with {arguments:string}")]
fn run_vk(world: &RefCell<World>, arguments: &str) {
    let arguments: Vec<&str> = arguments.split_whitespace().collect();
    world.borrow_mut().invoke(&arguments);
}

#[then("the exit code is {code:i32}")]
fn exit_code_is(world: &RefCell<World>, code: i32) {
    let world = world.borrow();
    let run = world.last_run();
    assert_eq!(run.code, code, "unexpected exit code: {run:?}");
}

#[then("stdout is empty")]
fn stdout_is_empty(world: &RefCell<World>) {
    let world = world.borrow();
    assert_eq!(world.last_run().stdout, "", "stdout must be empty");
}

#[then("stderr is one diagnostic document with code {code:string}")]
fn stderr_is_diagnostic(world: &RefCell<World>, code: &str) {
    let world = world.borrow();
    let document = world.last_run().stderr_document();
    assert_eq!(
        field(&document, "kind"),
        "vk.watch.diagnostic",
        "stderr must hold a diagnostic document: {document}"
    );
    assert_eq!(
        field(&document, "code"),
        code,
        "unexpected diagnostic: {document}"
    );
}

#[then("the diagnostic accepts {value:string}")]
fn diagnostic_accepts(world: &RefCell<World>, value: &str) {
    let world = world.borrow();
    let document = world.last_run().stderr_document();
    let accepted = field(&document, "accepted")
        .as_array()
        .expect("diagnostic lists accepted values");
    assert!(
        accepted.iter().any(|item| item == value),
        "accepted values {accepted:?} must include {value}"
    );
}

#[then("stderr does not contain {text:string}")]
fn stderr_lacks(world: &RefCell<World>, text: &str) {
    let world = world.borrow();
    let stderr = &world.last_run().stderr;
    assert!(
        !stderr.contains(text),
        "stderr must not contain {text}: {stderr}"
    );
}

#[then("stderr starts with {prefix:string}")]
fn stderr_starts_with(world: &RefCell<World>, prefix: &str) {
    let world = world.borrow();
    let stderr = &world.last_run().stderr;
    assert!(
        stderr.starts_with(prefix),
        "stderr must start with {prefix:?}: {stderr}"
    );
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "Invalid options are reported in machine framing"
)]
fn invalid_options_are_machine_framed(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "An unsupported resource names the supported ones"
)]
fn unsupported_resource_names_supported_ones(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A personal token on the command line is refused"
)]
fn personal_token_is_refused(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "Configuration cannot switch on machine framing"
)]
fn configuration_cannot_switch_framing(world: RefCell<World>) {
    drop(world);
}
