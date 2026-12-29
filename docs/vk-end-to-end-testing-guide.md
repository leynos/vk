<!-- markdownlint-disable MD013 MD053 -->

# A Comprehensive Guide to End-to-End Testing for the `vk` Command-Line Tool

<!-- markdownlint-disable MD033 MD038 -->

## A Primer on End-to-End Testing for the vk CLI

This document provides a definitive, expert-level guide to establishing a
comprehensive end-to-end (E2E) testing strategy for the `vk` command-line
interface (CLI). It transforms the foundational proposal into a practical,
actionable report, detailing the methodology, tools, and best practices
required to ensure the tool's long-term reliability, correctness, and
maintainability.

### Introduction to vk: Viewing Komments from the Terminal

The `vk` (View Komments) tool is a command-line utility written in Rust,
designed to streamline the developer code review workflow. Its primary function
is to fetch and display unresolved code review comments from GitHub pull
requests and issues directly within the terminal. The project's author is a
Staff Engineer at GitHub, lending significant domain credibility to the tool's
design and its focus on optimizing interactions within the GitHub ecosystem.[^1]

A core feature of `vk` is its commitment to a rich user experience, achieved
through the use of the `termimad` crate.[^2] This library enables the rendering
of formatted text, including Markdown, with colours, tables, and other styling
elements directly in the terminal.[^3] This focus on richly formatted output is
a key consideration for testing, as simple string comparisons are inadequate to
validate the visual correctness of the tool's output.

### The Imperative for E2E Testing in Network-Dependent CLIs

End-to-end testing, in the context of a command-line application, involves
treating the final compiled binary as a "black box".[^5] The test suite
interacts with the application solely through its public interface—command-line
arguments, environment variables, and standard input—and verifies its output,
exit code, and standard error streams. This approach simulates how a real user
interacts with the tool, providing the highest level of confidence in its
overall functionality.

For a tool like `vk`, a robust E2E testing strategy is not merely beneficial;
it is essential for several critical reasons:

- **Reliability:** The tool's fundamental purpose is to communicate with an
  external network service, the GitHub GraphQL API. While unit tests can verify
  individual functions, only E2E tests can validate the entire sequence of
  operations: parsing user input, constructing the correct API request,
  handling the response, and rendering the output.

- **Correctness:** The `vk` tool must correctly interpret a variety of user
  inputs, formulate valid GraphQL queries, parse the JSON responses, and
  translate that data into a formatted terminal display. E2E tests are uniquely
  positioned to verify this entire chain of correctness.

- **Regression Prevention:** As `vk` evolves with new features or bug fixes, a
  comprehensive E2E test suite acts as a critical safety net. It ensures that
  modifications in one area do not inadvertently break existing functionality
  in another, a cornerstone of maintainable software development.[^6]

- **User Experience (UX) Validation:** The use of `termimad` signifies that the
  visual presentation of data is a primary feature.[^7] The colours, layout,
  and formatting are integral to the tool's value. E2E tests, when combined
  with snapshot testing, provide the only effective means to validate this
  complex, styled output and prevent visual regressions.

The entire testing strategy outlined in this guide is built upon the principle
of **hermetic testing**. A hermetic test suite is one that is self-contained
and completely isolated from external dependencies. It does not rely on network
connectivity, the live state of the GitHub API, or the configuration of the
machine on which it runs. This isolation is the key to creating a test suite
that is fast, deterministic, and free from the "flakiness" that often plagues
tests with external dependencies. By achieving this hermetic state, the tests
can be run reliably anywhere, from a developer's local machine to a continuous
integration (CI) pipeline.

### Architectural Overview of the Chosen Testing Stack

> **Correction — how the harness actually works.** This guide was originally
> written around a Man-in-the-Middle (MITM) proxy design, and much of the
> discussion below still describes that aspirational approach. The implemented
> harness does not proxy or intercept traffic and performs no TLS
> interception. `start_mitm` in `crates/vk-test-support/src/utils.rs` and
> `start_mitm_capture`
> in `crates/vk-test-support/src/capture.rs` start plain hyper loopback stub
> servers.
> `vk_cmd` in `crates/vk-test-support/src/command.rs` points the binary at the
> stub through
> the `GITHUB_GRAPHQL_URL` and `GITHUB_API_URL` environment variables.
> The shared listener in `crates/vk-test-support/src/scripted_http.rs` accepts
> handlers
> supplied by those wrappers. The process tests run the same listener on a
> dedicated runtime through `ProcessListener`. The watch model supplies event
> frames and holds pending requests until cancellation. Async tests call
> `shutdown().await` to drain connections and surface responder assertions.
> Scripted JSON capture reserves one slot per request before reading the body.
> Empty bodies use JSON null. Malformed and oversized bodies receive errors.
> The project no longer depends on `third-wheel`. Treat the proxy examples
> below as historical context.

To achieve a hermetic and comprehensive E2E testing environment for `vk`, this
guide employs a carefully selected "testing triad" of Rust crates. Each
component serves a distinct and complementary purpose, working in concert to
provide a holistic solution.

- `assert_cmd`: This crate serves as the test orchestrator. It is responsible
  for invoking the compiled `vk` binary, simulating user input by providing
  command-line arguments and environment variables, and performing assertions
  on the process-level results. This includes checking the process exit code
  for success or failure and inspecting the contents of the standard error
  (`stderr`) stream for user-facing error messages.[^8]

- `hyper`, `hyper-util`, and `http-body-util`: These crates run the bounded
  loopback listener shared by the unit and integration tests. The test helpers
  send requests directly to it and record only the data each assertion needs.

- `insta`: This crate is the output verifier, specialized for snapshot testing.
  Given that `vk` produces complex, styled terminal output via `termimad`,
  `insta` is used to capture this raw output—including all ANSI escape codes
  for colour and formatting—and save it to a "snapshot" file.[^12] On
  subsequent test runs,

  `insta` compares the new output against the saved snapshot. Any deviation
  will cause the test to fail, allowing developers to either fix the regression
  or intentionally update the snapshot to reflect a desired change. This
  approach is vastly superior to manual string assertions for validating rich
  UIs.[^14]

Together, these tools form a powerful and cohesive system. `assert_cmd` drives
the application, loopback stub servers control its external environment, and
`insta` verifies its final output. This architecture enables the creation of a
test suite that is robust, maintainable, and provides the highest degree of
confidence in the correctness of the `vk` CLI.

## Establishing the Test Harness

A well-defined test harness is the foundation of a maintainable and effective
test suite. This section details the necessary steps to configure the project,
organize test files, and create an initial smoke test to validate the setup.

### Configuring Cargo.toml for a Robust Test Suite

In a Rust project, dependencies required only for testing, benchmarking, or
examples are placed in the `[dev-dependencies]` section of the `Cargo.toml`
file.[^15] This ensures that testing libraries are not compiled into the final
release binary, keeping it lean and free of unnecessary code.

The following dependencies are required to build the complete E2E test suite for
`vk`. Each one plays a specific, interconnected role within the test
architecture. For instance, loopback stubs require the `tokio` runtime, while
the shared fixture uses the same modern hyper stack as the application. The
stubs serve predefined JSON responses, which are loaded and handled using
`serde_json`. This interconnectedness highlights how the chosen stack forms a
self-contained ecosystem for testing.

To set up the project, add the following `[dev-dependencies]` section to the
`Cargo.toml` file:

```toml
[dev-dependencies]
assert_cmd = "2.0"
insta = { version = "1.43", features = ["redactions"] }
hyper = "1"
hyper-util = "0.1"
http-body-util = "0.1"
tokio = { version = "1.36.0", features = ["full", "test-util"] }
serde_json = "1.0"
tempfile = "3.22.0"
predicates = "3.1"
```

The table below outlines the purpose of each dependency within the test suite.

| Crate      | Recommended Version | Purpose in Test Suite                                                                                                                                   |
| ---------- | ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| assert_cmd | ~2.0                | The core test orchestrator for executing the vk binary and asserting on its behaviour.[^8]                                                              |
| insta      | ~1.43               | For snapshot testing of the styled terminal output, handling the complexity of termimad.[^17] The redactions feature is enabled to handle dynamic data. |
| hyper      | ~1.0                | Handles loopback HTTP requests using the same major version as the application.                                                                         |
| tokio      | ~1.0                | An async runtime for loopback stub servers and test logic. The test-util feature enables paused-clock tests.                                            |
| serde_json | ~1.0                | A utility for loading and manipulating the JSON fixture files used as mock API responses.                                                               |
| tempfile   | ~3.22               | For creating temporary configuration files and directories to test vk's configuration logic in an isolated manner.[^19]                                 |

### Test File Organization: Following Rust Conventions

maintain. Rust has a well-established convention for test organization:
integration tests are placed in a top-level `tests/` directory, which resides
alongside the `src/` directory.[^16] Each Rust file (

`.rs`) within the `tests/` directory is compiled and run as a separate test
crate.

For the `vk` project, the following structure is recommended:

```text
vk/
├── Cargo.toml
├── src/
│   └── main.rs
└── tests/
    ├── e2e.rs
    └── fixtures/
        └── pr_123_comments.json
```

- `tests/e2e.rs`: This file will contain the end-to-end tests. Naming it
  `e2e.rs` clearly communicates its purpose and distinguishes these tests from
  any unit tests that might exist within the `src/` directory.

- `tests/fixtures/`: This directory will house the JSON files used as mock API
  responses for the loopback server. Separating test data (fixtures) from test
  code (`e2e.rs`) is a crucial practice for keeping the test suite clean and
  organized.

- `pr_123_comments.json`: An example fixture file containing a valid JSON
  response from the GitHub GraphQL API for a specific pull request.

As the test suite grows, it can be further organized by creating submodules.
For example, tests related to configuration could be moved to `tests/config.rs`
and command-specific tests to `tests/pr_commands.rs`. This modular approach,
supported natively by Cargo's test runner, is a powerful pattern for
maintaining large test suites.[^20]

### A "Hello World" Test: The Foundational Smoke Test

Before building complex tests involving API mocking, it is essential to create
a simple "smoke test." This foundational test verifies that the basic test
harness is configured correctly and that the test runner can locate and execute
the `vk` binary. A perfect candidate for this is testing the `--help` flag.

The following code should be placed in `tests/e2e.rs`. It uses `assert_cmd` to
run `vk --help` and asserts that the command executes successfully and that its
output contains expected text.

```rust
// tests/e2e.rs
use assert_cmd::Command;
use predicates::prelude::*;

#[test]
fn test_help_output_is_displayed_successfully() {
    // Command::cargo_bin("vk") is the canonical way to create a Command
    // instance that points to the binary of the crate being tested.
    // It automatically finds the correct binary in the target directory. [8, 22]
    let mut cmd = Command::cargo_bin("vk").unwrap();

    // Use the.arg() method to pass a command-line argument.
    cmd.arg("--help");

    // The.assert() method executes the command and returns an Assert
    // object, which provides a fluent interface for making assertions.
    cmd.assert()
        //.success() asserts that the process exited with a status code of 0. [23]
       .success()
        //.stdout() asserts on the content of the standard output.
        // Here, we use a predicate to check that the output contains the string "Usage: vk".
        // Predicates provide more flexible matching than simple equality. [15]
       .stdout(predicate::str::contains("Usage: vk"));
}
```

To run this test, execute `cargo test` in the terminal. A successful run of
this test provides high confidence that:

<!-- mdformat off -->

1. The `[dev-dependencies]` are correctly configured.

2. Cargo's test runner can find and compile the `tests/e2e.rs` file.

3. `assert_cmd` is able to locate the `vk` binary produced by the build process.

4. The basic assertion mechanism is working as expected.

<!-- mdformat on -->

With this foundation in place, the next step is to introduce the complexity of
API mocking.

## Deterministic API behaviour via loopback stub servers

> **Note:** The implemented harness uses loopback stub servers, not a MITM
> proxy. This section preserves the original MITM-proxy design as background;
> the stub-server approach that the tests actually use is described at the end
> of the section and in `crates/vk-test-support/src/utils.rs`.

To create a truly hermetic test suite for a network-dependent application like
`vk`, it is imperative to isolate it from the actual network. Making live calls
to the GitHub API during tests is untenable; it would make the tests slow,
flaky (dependent on network conditions and API availability), and would require
valid authentication tokens, posing a security risk in CI environments. The
solution is to serve mock responses locally.

### Background: the role of a Man-in-the-Middle (MITM) proxy in testing

The following describes the aspirational MITM-proxy design and is retained as
background rather than a description of the implemented harness.

While one could attempt to mock the `GraphQLClient` struct within `vk`'s source
code, this approach has significant drawbacks for E2E testing. It would require
modifying the application code specifically for testing (e.g., with
`#[cfg(test)]` attributes), which moves away from true black-box testing.

One design uses a Man-in-the-Middle (MITM) proxy. This technique involves
placing a server *between* the application under test and the real API
endpoint. This proxy transparently intercepts all outgoing network traffic. For
testing, this allows us to capture requests intended for `api.github.com` and
return a controlled, deterministic response without the request ever leaving
the local machine. This method requires zero changes to the `vk` source code,
preserving the integrity of the black-box testing model.

The `third-wheel` crate was originally chosen for this purpose because it is a
lightweight MITM proxy written in Rust.[^11]

### What the implemented harness does instead

The tests point `vk` directly at a local stub server. Despite their historical
names, `start_mitm` in `crates/vk-test-support/src/utils.rs` and
`start_mitm_capture` in `crates/vk-test-support/src/capture.rs` bind a plain
hyper server to a loopback port and dispatch each request to a shared response
handler. The `vk_cmd` helper in `crates/vk-test-support/src/command.rs` sets the
`GITHUB_GRAPHQL_URL` and `GITHUB_API_URL` environment variables so the binary
sends its requests to that stub server. No proxying or TLS interception occurs,
and the shared listener uses modern `hyper` directly.

### Use the shared scripted server

The `ScriptedServer` helper returns each JSON response in order and records
parsed request bodies. The example below exercises the real loopback server.
The helper repeats an empty JSON response after the script is exhausted, so a
test that needs a specific response for every request should assert its hit
count as well.

```rust
use vk_test_support::scripted_http::{ScriptedReply, ScriptedServer};
use http_body_util::Full;
use hyper::{Request, body::Bytes};
use hyper_util::{client::legacy::Client, rt::TokioExecutor};

#[tokio::test]
async fn records_graphql_requests() {
    let server = ScriptedServer::start(vec![
        ScriptedReply::json(200, r#"{"data":{}}"#),
    ])
    .expect("start loopback server");
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let request = Request::builder()
        .method("POST")
        .uri(server.url())
        .body(Full::new(Bytes::from_static(
            br#"{"operationName":"Example","variables":{"number":7}}"#,
        )))
        .expect("build request");
    let response = client.request(request).await.expect("send request");
    assert_eq!(response.status(), 200, "scripted response status");
    assert_eq!(server.hits(), 1, "one request was sent");
    let recorded = server.requests();
    assert_eq!(recorded.len(), 1, "one request was recorded");
    assert_eq!(recorded[0]["operationName"], "Example", "operation was captured");
    assert_eq!(recorded[0]["variables"]["number"], 7, "variables were captured");
    server.shutdown().await;
}
```

A command test may use `crates/vk-test-support/src/utils.rs` for a mutable
response handler or `crates/vk-test-support/src/capture.rs` when it needs a raw
request body. Both delegate listener lifetime and connection cleanup to the
shared server. Stalled, truncated, and over-sized responses have separate
helpers because those failure modes require a particular socket or body
behaviour.

### Managing and Using Mock API Fixtures

To simulate realistic API responses, the mock server will serve content from
JSON files stored in the `tests/fixtures/` directory. These files contain
actual, valid responses captured from the GitHub GraphQL API.

**Example Fixture:** `tests/fixtures/pr_with_comments.json`

```json
{
  "data": {
    "repository": {
      "pullRequest": {
        "url": "https://github.com/leynos/vk/pull/1",
        "title": "Add initial implementation",
        "reviewThreads": {
          "nodes":
              }
            }
          ]
        }
      }
    }
  }
}
```

A simple helper function can be used to load these fixtures from disk:

```rust
// In tests/e2e.rs or helpers.rs
use std::fs;
use std::path::Path;

/// Loads a fixture file from the `tests/fixtures` directory.
fn load_fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
       .join("tests/fixtures")
       .join(name);
    fs::read_to_string(path).expect("Failed to load fixture file")
}
```

### Overriding the API Endpoint

With the mock server running, the final step is to instruct `vk` to send its
API requests to the mock server instead of the real GitHub API. The `vk` tool
is designed to be testable and respects the `GITHUB_GRAPHQL_URL` environment
variable to override the default API endpoint. The `assert_cmd` crate makes
setting this variable for the child process trivial using the `.env()` method.

### Simulating Diverse API Scenarios

The true power of this embedded mocking approach is the ability to easily
simulate a wide range of API behaviours to test `vk`'s resilience and error
handling.

Scenario 1: Successful Query

The test configures the handler to return the contents of a fixture with a 200
OK status.

```rust
// Inside a #[tokio::test] function
let (addr, handler) = start_mock_server().await;
let mock_response = load_fixture("pr_with_comments.json");

*handler.lock().unwrap() = Box::new(move |_req| {
    Response::builder()
       .status(StatusCode::OK)
       .header("Content-Type", "application/json")
       .body(Body::from(mock_response.clone()))
       .unwrap()
});

//... run vk command with.env("GITHUB_GRAPHQL_URL", format!("http://{}", addr))...
```

Scenario 2: GraphQL Error Response

GraphQL APIs typically return HTTP 200 OK even when the query contains errors,
placing the error details inside a JSON errors object. The mock server can
simulate this perfectly.

```rust
// Inside a #[tokio::test] function
let (addr, handler) = start_mock_server().await;
let error_response = r#"{
    "data": null,
    "errors":
    }]
}"#;

*handler.lock().unwrap() = Box::new(move |_req| {
    Response::builder()
       .status(StatusCode::OK)
       .header("Content-Type", "application/json")
       .body(Body::from(error_response))
       .unwrap()
});

//... run vk command and assert that stderr contains the GraphQL error message...
```

Scenario 3: Network Error

To test how vk handles network-level failures, the handler can be configured to
return an HTTP error status code like 503 Service Unavailable.

```rust
// Inside a #[tokio::test] function
let (addr, handler) = start_mock_server().await;

*handler.lock().unwrap() = Box::new(|_req| {
    Response::builder()
       .status(StatusCode::SERVICE_UNAVAILABLE)
       .body(Body::from("The service is temporarily unavailable."))
       .unwrap()
});

//... run vk command and assert that it fails with a network error message...
```

This level of programmatic control over the mock API's behaviour is what
enables the creation of a truly comprehensive and robust E2E test suite,
capable of verifying not just the "happy path" but also a wide variety of
failure modes.

## Driving the Application with assert_cmd

The `assert_cmd` crate is the engine of the E2E test suite, responsible for
executing the `vk` binary and simulating all forms of user interaction. Its
fluent, expressive API simplifies the process of setting up command-line
arguments, configuring the environment, and asserting on the results.[^9]

### Executing the vk Binary

The most reliable way to instantiate a command for the crate under test is
`Command::cargo_bin("vk")`.[^8] This function, provided by the

`CommandCargoExt` trait, asks Cargo for the location of the specified binary
artifact. This approach is vastly superior to hardcoding a path like
`target/debug/vk`, as it is resilient to changes in target architecture, build
profiles (debug vs. release), and workspace layout. The `.unwrap()` is
typically used here, as in a test context, a failure to find the binary is a
critical, unrecoverable error that should cause a panic.

```rust
use assert_cmd::Command;

// This creates a Command struct ready to be configured and executed.
let mut cmd = Command::cargo_bin("vk").unwrap();
```

### Simulating User Input: Arguments and Environment

A key function of E2E testing is to verify that the application responds
correctly to the full range of inputs a user can provide. `assert_cmd` provides
simple methods for this.

Command-Line Arguments:

The .arg() method adds a single argument, while .args() adds a collection of
arguments.[^22] This allows for testing simple commands as well as those with
multiple flags and values.

```rust
// Simulating `vk pr 123`
cmd.arg("pr").arg("123");

// Simulating `vk pr https://github.com/org/repo/pull/123`
cmd.args(&["pr", "https://github.com/org/repo/pull/123"]);
```

Environment Variables:

The .env() method is used to set environment variables for the child
process.[^8] This is critical for the

`vk` test suite, as it is used to provide the mock API URL and to test
configuration options like `GITHUB_TOKEN` and `VK_REPO`.[^24]

```rust
// Provide a mock authentication token.
cmd.env("GITHUB_TOKEN", "fake_token_for_testing");

// Specify the repository via an environment variable.
cmd.env("VK_REPO", "leynos/vk");

// Redirect the application to the mock API server.
let mock_server_url = format!("http://{}", addr);
cmd.env("GITHUB_GRAPHQL_URL", mock_server_url);
```

The `.env_clear()` method can also be used to ensure the child process starts
with a clean environment, preventing variables from the test runner's
environment from leaking into the test and causing non-deterministic behaviour.

### Asserting on Process Outcomes

A command-line tool communicates its result through two primary channels: its
exit code and its output to the standard error stream (`stderr`). `assert_cmd`
provides a powerful assertion API to validate both.

The chain begins with `.assert()`, which executes the command and returns an
`Assert` struct.

Asserting on Exit Codes:

The most common assertions relate to the success or failure of the command.

- `.success()`: Asserts that the process exited with a code of 0, indicating a
  successful operation.

- `.failure()`: Asserts that the process exited with a non-zero code,
  indicating that an error occurred.

- `.code(N)`: Asserts that the process exited with a specific integer code `N`.
  This is useful for testing applications that use different exit codes to
  signify different types of errors.[^23]

```rust
// Assert that the command completed successfully.
cmd.assert().success();

// Assert that the command failed as expected.
cmd.assert().failure().code(1);
```

Asserting on Standard Error (stderr):

When a CLI tool fails, it should print a helpful, human-readable error message
to stderr. It is crucial to test that these messages are correct and
informative. assert_cmd integrates with the predicates crate to allow for
flexible string matching on stderr.

```rust
use predicates::prelude::*;

// Command to test an invalid input.
let mut cmd = Command::cargo_bin("vk").unwrap();
cmd.arg("pr").arg("this-is-not-a-valid-url");

// Assert that the command fails and prints a specific error to stderr.
cmd.assert()
   .failure()
   .stderr(predicate::str::contains("Error: Invalid pull request reference"));
```

Using `predicate::str::contains` is often preferable to an exact match
(`predicate::eq`), as it makes the test less brittle to minor changes in error
message formatting (e.g., changes in capitalization or punctuation).

By combining these methods, a developer can precisely control the conditions
under which `vk` is run and rigorously validate that it behaves as expected,
both in successful scenarios and in a wide variety of error cases.

## Verifying Rich Terminal Output with insta Snapshot Testing

While `assert_cmd` is excellent for verifying process outcomes and `stderr`, it
is not well-suited for validating the complex output `vk` prints to standard
output (`stdout`). Because `vk` uses the `termimad` crate, its output is not
plain text; it is a rich tapestry of content formatted with ANSI escape codes
that control colours, bolding, table layouts, and more.[^2]

### The Case for Snapshot Testing with termimad

Attempting to validate this styled output with a traditional assertion like
`assert_eq!` would be a maintenance nightmare. A developer would have to
manually construct and hardcode strings containing cryptic escape sequences,
like `\u{1b} A snapshot testing library like `insta\` works by capturing the
*entire raw output* of a command on its first run and saving it to a dedicated
file (a "snapshot"). On all subsequent runs, the new output is compared to this
saved snapshot. If there is any difference, the test fails, and the library
presents a "diff" that clearly highlights the changes.[^13] This allows the
developer to:

<!-- mdformat off -->

1. Quickly identify an unintended change (a regression).

2. Consciously "approve" an intentional change, causing the snapshot to be
   updated with the new, correct output.

### Integrating insta with assert_cmd

The integration between `assert_cmd` and `insta` is seamless. The `stdout`
captured by `assert_cmd` is a vector of bytes (`Vec<u8>`), which can be easily
converted to a string and passed directly to an `insta` assertion macro.

The primary macro for this purpose is `insta::assert_snapshot!`. It takes the
value to be tested and compares it against a snapshot file, which it manages
automatically.

```rust
// Inside a test function...
let mut cmd = Command::cargo_bin("vk").unwrap();
//... configure cmd with args and env vars...

// Execute the command and capture its output.
let output = cmd.output().unwrap();

// Convert the raw stdout bytes to a UTF-8 string.
let stdout = String::from_utf8(output.stdout).unwrap();

// Assert that the stdout matches the stored snapshot.
// insta will automatically name the snapshot based on the test module and function name.
insta::assert_snapshot!(stdout);
```

### The Snapshot Lifecycle: Review and Update

The development workflow with `insta` is designed to be interactive and
intuitive, revolving around the `cargo-insta` command-line tool.[^13]

1. **First Run and Snapshot Creation:** When a test containing
   `insta::assert_snapshot!` is run for the first time, there is no existing
   snapshot to compare against. The test will fail with a message like
   `Error: New snapshot 'e2e__my_test_name' created.` Simultaneously, `insta`
   creates a new file, for example, `tests/snapshots/e2e__my_test_name.snap`.
   This file contains the raw `stdout` captured during the test run.

2. **Reviewing the Snapshot:** The developer's next step is to open the newly
   created `.snap` file and inspect its contents. This is the "approval" step
   of approval testing. The developer verifies that the output, including all
   styling, is correct.

3. **Interactive Review and Acceptance with** `cargo insta review`**:** Instead
   of manually managing files, the recommended workflow is to use the
   interactive review tool. After running the tests, the developer runs
   `cargo insta review`. This tool will find all pending (new or changed)
   snapshots and present them one by one with a colourful diff. The developer
   has several options for each snapshot 13:

   - **Accept (**`a` **or** `Enter`**):** Approves the new snapshot. `insta`
     will update the `.snap` file (or remove the `.new` extension).

   - **Reject (**`r` **or** `Escape`**):** Rejects the change. `insta` will
     delete the pending snapshot file, and the test will continue to fail until
     the code is fixed.

   - **Skip (**`s` **or** `Space`**):** Skips reviewing this snapshot for now,
     leaving it in a pending state.

4. **Non-Interactive Updates (for CI/CD):** The `INSTA_UPDATE` environment
   variable controls `insta`'s behaviour in non-interactive environments like CI
   pipelines.[^13]

<!-- mdformat on -->

- `INSTA_UPDATE=no`: This is the default behaviour in most CI environments.
  If a snapshot mismatch is found, the test fails, and no files are written.
  This is the correct setting for CI, as it should only verify, not update,
  tests.

- `INSTA_UPDATE=always`: This mode will cause `insta` to automatically
  overwrite any mismatched snapshots with the new output. This can be useful
  for bulk-updating many snapshots after a large, intentional change, but it
  should be used with extreme caution as it bypasses the crucial review step.

- `INSTA_UPDATE=new`: This is the default for local runs. It writes new or
  changed snapshots to files with a `.new` extension, marking them as pending
  for review with `cargo insta review`.

### Handling Non-Deterministic Data with Redactions

Sometimes, application output contains data that changes on every run, such as
timestamps, unique identifiers, or performance measurements. This
non-determinism would cause snapshot tests to fail on every execution. `insta`
provides a powerful solution for this: **redactions**.[^13]

Redactions allow you to specify patterns to be replaced with a static
placeholder before the comparison happens. This is done by providing a second
argument to the assertion macro.

Suppose `vk`'s output included a timestamp of when the data was fetched, like
`Fetched at: 2023-10-27T10:00:00Z`. This would break the snapshot on every run.
A redaction can be used to stabilize it:

```rust
let output = cmd.output().unwrap();
let stdout = String::from_utf8(output.stdout).unwrap();

// The second argument to the macro is a map-like expression for redactions.
insta::assert_snapshot!(stdout, {
    // The key is the static placeholder that will appear in the snapshot.
    // The value is a regular expression that matches the dynamic data.
    "[timestamp]" => r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z"
});
```

When this test runs, any string matching the regex (e.g.,
`2023-10-27T10:00:00Z`) will be replaced with the literal string `[timestamp]`
before being compared to the snapshot. The `.snap` file itself will contain
`[timestamp]`, making the test deterministic and robust against changing data.

## A complete command test

The maintained example is [`tests/e2e/pr_basic.rs`](../tests/e2e/pr_basic.rs).
Its scenarios start a loopback listener with `start_mitm`, set the child
process's `GITHUB_GRAPHQL_URL` and `GITHUB_TOKEN`, and run the compiled `vk`
binary. They assert the process status and rendered output after the server has
answered the scripted GraphQL request. The fixtures in `tests/fixtures/`
provide stable response bodies. The code in that test is exercised by
`make test` and should be copied from the current checkout when adding a new
command scenario.

## Advanced Techniques and Maintainability Patterns

A test suite is a living part of a software project that must be maintained and
scaled over time. This section covers advanced techniques for testing complex
scenarios and discusses best practices that ensure the test suite remains
clean, understandable, and effective as the `vk` tool evolves.

### Testing Configuration Sources with tempfile

The `vk` tool uses the `ortho_config` library, which provides a layered
configuration system. Settings can be sourced from command-line arguments,
environment variables, or configuration files. While testing arguments and
environment variables is straightforward with `assert_cmd`, testing file-based
configuration presents a challenge: how to do so without creating permanent
test files that clutter the project repository and create stateful dependencies
between test runs.

The `tempfile` crate provides an elegant solution by enabling the creation of
temporary files and directories that are automatically cleaned up when they go
out of scope.[^19]

The following example demonstrates how to test that `vk` correctly reads a
repository setting from a temporary configuration file.

```rust
use assert_cmd::Command;
use std::io::Write;
use tempfile::NamedTempFile;

#[tokio::test]
async fn test_configuration_is_read_from_temp_file() {
    // ARRANGE
    // 1. Create a temporary configuration file.
    let mut config_file = NamedTempFile::new().unwrap();
    // 2. Write the desired configuration into the file.
    writeln!(config_file, "repo = \"leynos/vk\"").unwrap();

    // 3. Set up the mock server (as in previous sections).
    let (addr, handler) = start_mock_server().await;
    let mock_response = load_fixture("pr_with_comments.json");
    *handler.lock().unwrap() = Box::new(move |_req| {
        Response::builder().body(Body::from(mock_response.clone())).unwrap()
    });

    // ACT
    let mut cmd = Command::cargo_bin("vk").unwrap();
    cmd
       .env("GITHUB_GRAPHQL_URL", format!("http://{}", addr))
       .env("GITHUB_TOKEN", "dummy_token")
        // 4. Point the command to the temporary config file.
        // Here we use an argument, but one could also use.current_dir()
        // if the app searches in the current directory.
       .arg("--config")
       .arg(config_file.path()) // Pass the path of the temporary file.
       .args(&["pr", "1"]);     // Use a PR number, relying on the repo from the file.

    // ASSERT
    let output = cmd.output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    insta::assert_snapshot!(stdout);

    // 5. Cleanup is automatic. `config_file` is dropped here, and the
    // underlying file on disk is deleted.
}
```

This pattern allows for exhaustive testing of all file-based configuration
scenarios in a completely isolated and self-cleaning manner.

### Strategies for Testing Error Conditions

Thoroughly testing failure paths is just as critical as testing successful
ones. A robust application should fail gracefully and provide clear, actionable
feedback to the user.[^23] The E2E test suite should verify this behaviour.

Here is a checklist of essential error conditions to test for `vk`:

- **Invalid User Input:**

  - **Scenario:** The user provides an invalid pull request reference (e.g.,
    `vk pr not-a-number`).

  - **Test Strategy:** Run the command with the invalid input. Use `assert_cmd`
    to assert `.failure()` and
    `.stderr(predicate::str::contains("Invalid reference"))`. No API mocking is
    needed as the input validation should fail early.

- **API-Level Errors:**

  - **Scenario:** The user requests a pull request that does not exist (e.g.,
    `vk pr 999999`). The GitHub API will return a valid JSON response
    containing an `errors` object.

  - **Test Strategy:** Configure the scripted server to serve a fixture
    containing a
    GraphQL error payload. Assert that `vk` exits with a failure code and that
    the error message from the API is printed to `stderr`.

- **Network Failures:**

  - **Scenario:** The GitHub API is down or there is a network connectivity
    issue.

  - **Test Strategy:** Configure the scripted server to return an HTTP
    `503 Service Unavailable` status code or to simply close the connection
    without responding. Assert that `vk` fails and prints a user-friendly
    network error message to `stderr` (e.g., "Error: Failed to connect to
    GitHub API").

- **Missing Configuration:**

  - **Scenario:** The user runs a command like `vk pr 123` without having
    specified a repository via a config file, environment variable (`VK_REPO`),
    or a full URL.

  - **Test Strategy:** Run the command with a cleared environment
    (`.env_clear()`) and no config file argument. Assert that the command fails
    and `stderr` contains a message like "Error: Repository not specified".

### Best Practices for a Scalable Test Suite

As a project grows, so does its test suite. Without deliberate care, tests can
become slow, brittle, and difficult to maintain. The following best practices
help ensure the long-term health of the test suite.

- **Descriptive Test Naming:** Test function names should clearly describe the
  scenario being tested. A name like
  `test_pr_command_fails_gracefully_on_api_error` is far more informative than
  `test_pr_error1`.[^25] This makes it easier to identify the purpose of a test
  and to diagnose failures.

- **Refactor with Helper Functions:** Repetitive setup and teardown logic
  should be extracted into helper functions. The `start_mock_server` function
  is a prime example. This practice, often referred to as making code DRY
  (Don't Repeat Yourself), keeps the body of the test functions focused on the
  specific Arrange-Act-Assert logic for that scenario, making them shorter and
  easier to read.[^21] These helpers can be placed in a shared

  `tests/helpers.rs` module.

- **Logical Test Organization:** As the number of tests increases, group them
  into separate files based on the functionality they cover. For example 16:

  - `tests/pr_commands.rs`: Tests related to the `vk pr` subcommand.

  - `tests/issue_commands.rs`: Tests for the `vk issue` subcommand.

  - tests/config.rs: Tests specifically for configuration logic.

    Cargo will automatically discover and run all tests in these files. This
    modular structure makes the test suite much easier to navigate.

- **The Library/Binary Crate Pattern:** For maximum testability and code reuse,
  consider structuring the project with a library crate (`src/lib.rs`) and a
  very thin binary crate (`src/main.rs`).[^15] The library would contain all
  the core application logic (API interaction, data processing, rendering
  logic), while the binary would only be responsible for parsing command-line
  arguments and calling the library functions. This pattern allows for the core
  logic to be tested with traditional unit and integration tests, complementing
  the black-box E2E suite and providing a more layered testing strategy. While
  a full refactoring is beyond the scope of this guide, it represents a mature
  evolutionary path for the project's architecture.

By adopting these advanced techniques and maintainability patterns, the `vk`
test suite can effectively scale with the application, providing a lasting
foundation of quality and confidence for future development.

## Works cited

<!-- mdformat off -->

\[^1\]: People following @[vee.cool](http://vee.cool) — Bluesky, accessed on
July 20, 2025, <https://web-cdn.bsky.app/profile/vee.cool/followers>

\[^2\]: Canop/termimad: A library to display rich (Markdown) snippets and texts
in a rust terminal application - GitHub, accessed on July 20, 2025,
<https://github.com/Canop/termimad>

\[^3\]: Termimad: use Markdown to display rich text in a terminal application -
Rust Users Forum, accessed on July 20, 2025,
<https://users.rust-lang.org/t/termimad-use-markdown-to-display-rich-text-in-a-terminal-application/29386>

\[^4\]: termimad - Rust - Docs.rs, accessed on July 20, 2025,
<https://docs.rs/termimad>

\[^5\]: The Hitchhiker's Guide to E2E Testing | by Tally Barak - Medium,
accessed on July 20, 2025,
<https://tally-b.medium.com/the-hitchhikers-guide-to-e2e-testing-b2a9eebeeb27>

\[^6\]: How to Write Tests - The Rust Programming Language - Rust
Documentation, accessed on July 20, 2025,
<https://doc.rust-lang.org/book/ch11-01-writing-tests.html>

\[^7\]: termimad - [crates.io](http://crates.io): Rust Package Registry,
accessed on July 20, 2025, <https://crates.io/crates/termimad/0.9.7>

\[^8\]: assert_cmd - Rust - [Docs.rs](http://Docs.rs), accessed on
July 20, 2025, <https://docs.rs/assert_cmd>

\[^9\]: assert_cmd - [crates.io](http://crates.io): Rust Package Registry,
accessed on July 20, 2025, <https://crates.io/crates/assert_cmd>

\[^10\]: assert_cmd - GitHub, accessed on July 20, 2025,
<https://github.com/assert-rs/assert_cmd>

\[^11\]: campbellC/third-wheel: A rust implementation of a man-in … - GitHub,
accessed on July 20, 2025, <https://github.com/campbellC/third-wheel>

\[^12\]: Overview | Insta Snapshots, accessed on July 20, 2025,
<https://insta.rs/docs/>

\[^13\]: insta - Rust - [Docs.rs](http://Docs.rs), accessed on July 20, 2025,
<https://docs.rs/insta>

\[^14\]: Insta Snapshots, accessed on July 20, 2025, <https://insta.rs/>

\[^15\]: Testing - Command Line Applications in Rust, accessed on
July 20, 2025, <https://rust-cli.github.io/book/tutorial/testing.html>

\[^16\]: Test Organization - The Rust Programming Language, accessed on
July 20, 2025, <https://doc.rust-lang.org/book/ch11-03-test-organization.html>

\[^17\]: insta - [crates.io](http://crates.io): Rust Package Registry, accessed
on July 20, 2025, <https://crates.io/crates/insta>

\[^19\]: tempfile - Rust - [Docs.rs](http://Docs.rs), accessed on
July 20, 2025, <https://docs.rs/tempfile>

\[^20\]: Should unit tests really be put in the same file as the source? - Rust
Users Forum, accessed on July 20, 2025,
<https://users.rust-lang.org/t/should-unit-tests-really-be-put-in-the-same-file-as-the-source/62153>

\[^21\]: Skeleton And Principles For A Maintainable Test Suite | Luca Palmieri,
accessed on July 20, 2025,
<https://lpalmieri.com/posts/skeleton-and-principles-for-a-maintainable-test-suite/>

\[^22\]: Command in assert_cmd::cmd - Rust - [Docs.rs](http://Docs.rs),
accessed on July 20, 2025,
<https://docs.rs/assert_cmd/latest/assert_cmd/cmd/struct.Command.html>

\[^23\]: How I test Rust command-line apps with assert_cmd - alexwlchan,
accessed on July 20, 2025,
<https://alexwlchan.net/2025/testing-rust-cli-apps-with-assert-cmd/>

\[^24\]: assert_cmd for n00bs : r/rust - Reddit, accessed on July 20, 2025,
<https://www.reddit.com/r/rust/comments/e2kfsr/assert_cmd_for_n00bs/>

\[^25\]: Ultimate Guide to Testing and Debugging Rust Code | 2024 - Rapid
Innovation, accessed on July 20, 2025,
<https://www.rapidinnovation.io/post/testing-and-debugging-rust-code>

<!-- mdformat on -->

## Check the pinned simulator integration

The three command features in `tests/command_bdd.rs` exercise the binary
against the shared scripted listener. Check the exit status, both streams,
requests, and successful JSON Lines transcripts together. A successful
`resolve` is silent even when standard output is unwritable. The other two
commands must surface a failed write. In the silent case the absence of a write
is the contract. Check both the successful transcript and the actual mutation,
so an early exit cannot pass the test.

The checks in `tests/command_bdd/operations.rs` compare the operation name,
repository and number on every lookup, including failed responses. Resolution
must send the returned thread ID to the mutation. This distinguishes the
mutation from a repeated lookup with the same request count.

For an independent protocol check, use a clean Rentaneko checkout at
`f7fafa13af8d58e2a8a3581947e84404d2521525`. Its Bun lockfile pins Simulacat
Core at `cd6fd27210dc728979e70e4524072ac4ecedcc58`. Before testing, run
`cargo fetch --locked` in both projects and `bun install --frozen-lockfile` in
Rentaneko. From the VK checkout, run the following command with the path to
that Rentaneko tree.

```sh
make test-rentaneko RENTANEKO_DIR=/absolute/path/to/rentaneko
```

This optional target uses offline Cargo builds in each project's default target
directory. VK uses the test gate's inherited flags, parallel frontend and Linux
mold settings. Rentaneko uses its own development profile and toolchain. The
example verifies five rejected issue references, a valid GraphQL issue request,
and reply scenarios against loopback servers.
