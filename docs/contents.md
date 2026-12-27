# Documentation contents

- [Documentation contents](contents.md): Start here for an index of the
  repository's long-lived documentation.

## Project guides

- [README](../README.md): Use this for a concise project overview,
  installation guidance, and everyday command examples.
- [User's guide](users-guide.md): Use this for user-facing workflows,
  configuration entry points, and command behaviour.
- [Developer's guide](developers-guide.md): Use this for maintainer workflow,
  validation commands, and implementation conventions.
- [GitHub token guide](github-token.md): Use this to configure the GitHub token
  required by `vk` when reading pull request review data.
- [Ortho Config users' guide](ortho-config-users-guide.md): Use this for
  configuration file behaviour powered by `ortho_config` v0.12.0.
- [End-to-end testing guide](vk-end-to-end-testing-guide.md): Use this to
  understand the repository's end-to-end test strategy and fixtures.

## Design and reference

- [Proposed VK PR timeline](vk-pr-agent-design.md) covers review groups,
  terminal and machine output, and local hiding.
- [VK design](vk-design.md): Use this for the application architecture,
  component responsibilities, and design rationale.
- [VK watch design](vk-watch-design.md): Use this for the `vk watch`
  command: stand-alone CI observation, GitHub App credentials, quota admission,
  and the machine output contract, with notes on what was delivered.
- [VK reply design](vk-reply-design.md) describes the experimental comment
  command and its [implementation plan](execplans/vk-reply.md), with
  [ADR 0006](adrs/adr-0006-reply-token-file-pools.md) covering explicit pool
  selection.
- [Repository layout](repository-layout.md): Use this to understand where source
  code, tests, documentation, fixtures, and build tooling live.
- [Documentation style guide](documentation-style-guide.md): Use this for
  spelling, formatting, and document-structure rules.

## Architecture decision records

- [ADR 001: GitHub API client](adrs/adr-0001-github-api-client-modernisation.md):
  Records the accepted decision to serve REST through octocrab, move the
  bespoke GraphQL client onto hyper transport, and add `graphql_client` code
  generation for typed queries.
- [ADR 002: Main owns coverage publication](adrs/adr-0002-main-owns-coverage-publication.md):
  Records why only the push-to-`main` workflow contacts CodeScene, why pull
  requests ratchet coverage instead, and why the token lives on the upload step
  alone.
- [ADR 003: `vk watch` authenticates as a GitHub App](adrs/adr-0003-watch-app-authentication.md):
  Records why `vk watch` uses a short-lived, read-only installation token and
  refuses a personal token.
- [ADR 004](adrs/adr-0004-reply-token-pool-identity.md) records the dedicated
  posting identity used by `vk reply`.
- [ADR 0005](adrs/adr-0005-isolate-reply-transport.md) isolates certificate
  trust between `reply` and `resolve`.
- [ADR 0006](adrs/adr-0006-reply-token-file-pools.md) allows an explicitly
  selected token-file pool for `vk reply` and amends ADR 004.
- [ADR 0007](adrs/adr-0007-project-one-review-timeline.md) proposes a shared
  review timeline for all output modes.
- [ADR 0012](adrs/adr-0012-shared-app-authentication-for-commands.md) records
  shared GitHub App sign-in, per-command permissions, and identity selection for
  `pr`, `issue`, and `resolve`, plus the `--message` restriction for `resolve`.
- [ADR 0010](adrs/adr-0010-validated-github-identifiers.md) records the shared
  validation boundary and typed GitHub identities used by command adapters.

## Migration guides

- [GraphQL transport migration guide](graphql-transport-migration-guide.md):
  Use this when adapting `vk` deployments to the direct Hyper and rustls
  transport's proxy and redirect boundaries.
- [Ortho Config v0.6.0 migration guide](ortho-config-v0-6-0-migration-guide.md):
  Use this when migrating configuration behaviour from older `ortho_config`
  releases.
- [Ortho Config v0.7.0 migration guide](ortho-config-v0-7-0-migration-guide.md):
  Use this when updating configuration semantics for the v0.7.0 integration.
- [Ortho Config v0.12.0 migration guide](https://github.com/leynos/ortho-config/blob/00d273c3bf3fa0b8009195c67be354df907c4a41/docs/v0-12-0-migration-guide.md):
  Use this when upgrading from v0.11.0, including fail-closed selectors,
  required-value reporting, and merge precedence. The
  [local byte-for-byte copy](ortho-config-v0-12-0-migration-guide.md) is kept
  for search and provenance.
- [vk v0.6.0 migration guide](vk-v0-6-0-migration-guide.md): Use this when
  upgrading `vk` itself, covering fail-closed selectors, selected-file
  subcommands, literal arguments after `--`, collection precedence, and Windows
  path handling.

## Execution plans

- [Execution plans](execplans/): Use this directory for living implementation
  plans that need to survive context handoffs.
  - [Adopt octocrab](execplans/adopt-octocrab.md):
    Records the living plan to modernize GitHub API access: octocrab for REST,
    hyper transport for the bespoke GraphQL client, and `graphql_client`
    code generation for typed queries.
  - [Adopt Ortho Config v0.8.0](execplans/adopt-ortho-config-v0-8-0.md): Use
    this for the recorded plan behind the v0.8.0 configuration adoption work.
  - [Migrate to Ortho Config v0.12.0](execplans/issue-446-migrate-from-ortho-config-v0-11-0-to-v0-12-0.md):
    Records the living plan for the v0.11.0 to v0.12.0 migration.
  - [Implement `vk watch`](execplans/watch-subcommand.md):
    Records the living plan for the stand-alone CI observation command.
  - [Refuse malformed repository defaults](execplans/issue-481-refuse-malformed-repo.md):
    Records repository validation before Git or API work.
  - [Separate reference parsing from discovery](execplans/issue-504-separate-reference-parsing.md):
    Records pure parsing and bounded asynchronous Git discovery.
  - [Type GitHub identifiers](execplans/issue-502-typed-identifiers.md):
    Records the boundary validation and type migration for GitHub identifiers.
  - [Support token-file pools for `vk reply`][execplan-474]:
    Records the living plan for explicit pool selection in the reply command.
  - [Authenticate commands as the GitHub App](execplans/issue-469-authenticate-vk-pr-vk-issue-and-vk-resolve-as-the-github-app.md):
    Records the plan for sharing App authentication with `pr`, `issue`, and
    `resolve`.

[execplan-474]: execplans/issue-474-support-comenq-style-token-file-pools-for-vk-reply.md

## Vendored OrthoConfig documents

The OrthoConfig guides are imported byte-for-byte from `leynos/ortho-config` tag
`v0.12.0` (annotated tag object `33317381aeab22b4639aa1733658b1c23e2baa2a`,
commit `00d273c3bf3fa0b8009195c67be354df907c4a41`). Their SHA-256 digests are
verified on import and the files must not be edited in place.

Read the upstream entries for navigation; the local byte-for-byte copies are
retained for search and provenance, but their relative links keep the upstream
spelling and do not resolve to the intended local documents.

- [Ortho Config users' guide at `v0.12.0`](https://github.com/leynos/ortho-config/blob/00d273c3bf3fa0b8009195c67be354df907c4a41/docs/users-guide.md):
  imported to `ortho-config-users-guide.md`; SHA-256
  `cf9bfb6f8d1b51a6153cca43d1c3b11d1ce9078a62e1163e7d889772bd5e7eaf`.
- [Ortho Config v0.12.0 migration guide at `v0.12.0`](https://github.com/leynos/ortho-config/blob/00d273c3bf3fa0b8009195c67be354df907c4a41/docs/v0-12-0-migration-guide.md):
  imported to `ortho-config-v0-12-0-migration-guide.md`; SHA-256
  `1df1d8a62835f0208af65ea88121fb4c6a8a2c174bfe1e8a679077a9d77447e1`.

Relative links inside the imported files are resolved as follows:

- `users-guide.md#...` maps to `ortho-config-users-guide.md#...`.
- `v0-12-0-migration-guide.md#...` maps to
  `ortho-config-v0-12-0-migration-guide.md#...`.
- Any other relative path under `docs/` maps to
  `https://github.com/leynos/ortho-config/blob/00d273c3bf3fa0b8009195c67be354df907c4a41/docs/<path>`.
- A `../` path maps to the same commit URL with the leading `../` removed,
  for example `../CHANGELOG.md`, `../README.md`, `../examples/`, and
  `../ortho_l10n/`.
