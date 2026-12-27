# Architectural decision record (ADR) 0011: Separate command and GraphQL crates

## Status

Accepted (2026-12-26). Keep one definition of each command argument type and
separate the reusable GraphQL executor from command policy and test fixtures.

## Date

2026-12-26.

## Context and problem statement

[ADR 0001](adr-0001-github-api-client-modernisation.md) selected a direct Hyper
transport and schema-checked operations. Two clients grew around the same
protocol. A personal-token command can retry a safe read within a budget. A
watch must obtain admission before each request. Moving the whole command
client into a shared library would couple watch to the wrong policy.

The executable and library also compiled separate copies of the argument
modules. A successful test of library argument merging could therefore miss a
change to the type used by the executable. Shipping test fixtures through the
library exposed an HTTP server to every consumer.

## Decision drivers

- Use the same Rust types for argument tests and command execution.
- Make the GraphQL boundary independently buildable and testable.
- Keep credential selection, admission, domain projections, and user-facing
  failure policy under the control of each caller.

## Options considered

A single library containing the application would allow a thin executable but
would tie reuse of the protocol to the CLI and its configuration graph. Keeping
two source declarations with the same path still creates distinct Rust types.
Separate workspace packages let Cargo enforce dependency direction.

## Decision outcome

The `vk` library owns argument definitions and reusable presentation code. The
binary composes commands, selects credentials, and maps their outcomes to
process exits. Unit and integration tests import `vk-test-support` as a
development dependency. It owns shared output assertions, bounded scripted HTTP
responses, and Git fixtures.

The `vk-graphql` library owns operation execution, response decoding, typed
errors, pagination, and the Hyper adapter. Consumers own operation documents
and any schema they select. The derive macro resolves `schema_path` and
`query_path` relative to the consuming package's `CARGO_MANIFEST_DIR`. The VK
operations therefore continue to refer to `graphql/schema.docs.graphql` from
the root package. The executor has no reason to parse that schema.

Both supporting packages are private, versioned independently from the VK
executable, and consumed through versioned workspace paths. Change their
callers and examples in the same pull request when an interface changes.
External publication requires a separate compatibility and release decision.

## Known risks and limitations

A derive still parses its consumer's schema during compilation. The GitHub
schema contains 72,911 lines. Keeping generated types inside feature adapters
limits where this cost occurs. A core-only build cannot establish that the
GitHub query documents still match that schema. The application's compile-fail
fixtures and end-to-end tests cover that contract.

## Architectural rationale

A caller can substitute an admitted transport without changing decoding or
pagination. This keeps the quota ledger authoritative for watch. A standalone
build of the protocol library checks that the implementation can operate
independently of the application.
