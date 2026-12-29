# Repository layout

This document describes the current repository structure for contributors. It
is the canonical place for path responsibilities and tree-orientation guidance.

## Top-level tree

The following tree is a compact orientation sketch, not an exhaustive file
listing.

```plaintext
.
├── .github/
├── docs/
│   └── execplans/
├── graphql/
├── src/
│   ├── api/
│   ├── branch_pr/
│   ├── cli_common/
│   ├── commands/
│   │   └── review.rs
│   ├── dispatch.rs
│   ├── printer/
│   ├── ref_parser/
│   ├── reply/
│   ├── resolve/
│   ├── review_threads/
│   └── watch/
├── tests/
│   ├── e2e/
│   ├── features/
│   ├── fixtures/
│   ├── snapshots/
│   ├── support/
│   └── workflow_contracts/
├── AGENTS.md
├── Cargo.toml
├── Makefile
└── README.md
```

_Figure 1: Compact repository tree for contributor orientation._

## Path responsibilities

- `.github/`: GitHub automation and dependency-management configuration.
- `docs/`: Long-lived user, developer, design, migration, and reference
  documentation.
- `docs/execplans/`: Living implementation plans that record progress,
  decisions, and handoff context.
- `graphql/`: Vendored GitHub GraphQL schema and the operation documents that
  `graphql_client` codegen validates against it at compile time. See
  [graphql/README.md](../graphql/README.md).
- `crates/vk-test-support/`: Development-only Git, output, and scripted
  HTTP fixtures shared by unit and integration tests.
- `src/`: Rust source code for the `vk` library and command-line application.
  The library owns the argument types and presentation helpers. The binary
  imports these definitions and owns dispatch and command execution.
- `src/agent_context.rs`: The `vk context` document, assembled from the
  `clap` grammar and each command's declared metadata.
- `src/api/`: VK client construction, transcripts, and GitHub wire adapters.
- `crates/vk-graphql/`: GraphQL execution, transport, decoding, retry, and
  pagination. The standalone example has its own small schema.
- `src/branch_pr/`: Pull request discovery for the current Git branch.
- `src/commands/`: Command handlers and command-level orchestration.
- `src/commands/review.rs`: Thread selection, empty-state reasons and grouped
  review projection, separate from network adapters and terminal output.
- `src/dispatch.rs`: Exhaustive command routing and deferred loading of
  personal configuration after command selection.
- `src/fs_access.rs`: Capability-based file access for user-supplied and
  Git-reported paths.
- `crates/vk-graphql/src/github_rate_limit.rs` interprets GitHub rate-limit
  responses for the GraphQL, reply, and watch adapters.
- `src/printer/`: Terminal output formatting and presentation logic.
- `src/ref_parser/`: GitHub reference parsing and Git integration helpers.
- `src/reply/` owns comment validation, composition, the reply use case,
  credential checks and the REST adapter. Executable scenarios live in
  `tests/features/reply.feature` and `tests/reply_bdd/`.
- `src/resolve/`: Review-thread resolution through GraphQL and optional REST
  paths.
- `src/review_threads/`: Review-thread domain modelling and related behaviour.
- `src/watch/`: The `vk watch` observer: GitHub App authentication, the
  observation state machine, and its output documents.
- `tests/`: Integration, command-line, end-to-end, and regression tests.
- `tests/e2e/`: End-to-end tests that exercise externally observable workflows.
- `tests/features/`: Gherkin feature files bound by `rstest-bdd` step
  definitions in `tests/`.
- `tests/fixtures/`: Stable sample data used by tests.
- `tests/snapshots/`: `insta` snapshot output; update deliberately and review
  diffs carefully.
- `tests/cli_merge_suite/`: Argument merge cases and helpers for
  `tests/cli_args_merge.rs`. Shared HTTP and Git fixtures live in
  `crates/vk-test-support/`.
- `tests/workflow_contracts/`: Modules of the `tests/workflow_contracts.rs`
  binary, which holds contracts over the repository's own workflow files; the
  reader they share lives in `tests/support/workflows/`.
- `AGENTS.md`: Repository-specific agent instructions and quality-gate
  expectations.
- `Cargo.toml`: Crate metadata, dependencies, features, and lint configuration.
- `Makefile`: Canonical local commands for formatting, linting, testing, and
  docs checks.
- `README.md`: Public project overview and quick-start documentation.

## Source and test conventions

Source modules are grouped by feature responsibility rather than by technical
layer. Keep related parsing, command, API, and rendering behaviour close to the
module that owns it. Shared code should move only when it has a clear ownership
boundary and reuse policy.

Tests live under `tests/` when they exercise public or integration behaviour.
Module-local tests may live beside implementation files where they validate
private behaviour. Test fixtures and snapshots are long-lived artefacts and
should be updated only when the expected behaviour changes deliberately.

## Generated and build artefacts

Cargo build output belongs in `target/` and is not part of the documented
source tree. Do not commit generated build output. Snapshot files under
`tests/snapshots/` are committed test artefacts, not disposable build output.
