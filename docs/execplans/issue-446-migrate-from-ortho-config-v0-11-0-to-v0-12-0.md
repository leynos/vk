# Migrate from `ortho_config` v0.11.0 to v0.12.0

This ExecPlan (execution plan) is a living document. The sections `Constraints`,
`Tolerances`, `Risks`, `Progress`, `Surprises & discoveries`, `Decision log`,
`Outcomes & retrospective`, `Conformance basis`, and `Verification plan` must
be kept up to date as work proceeds.

Status: IN PROGRESS

Branch: `issue-446-migrate-from-ortho-config-v0-11-0-to-v0-12-0`

Roadmap item: none. Issue [#446](https://github.com/leynos/vk/issues/446)
authorizes implementation, validation, and a draft pull request, and asks to
leave merge and release to the maintainer. The operator's execution instruction
separately authorizes merge once equilibrium is reached. No release is
authorized.

## Purpose / big picture

`vk` reads its global and per-subcommand settings through the `ortho_config`
crate. This plan moves the application from the published `ortho_config`
v0.11.0 release to the published v0.12.0 release without changing the
application's command-line surface, configuration precedence, localization
behaviour, terminal output, exit statuses, or generated artefacts. The change
is observable to a maintainer as a dependency graph in which `ortho_config`,
`ortho_config_macros`, and (when present) `ortho_l10n` resolve to 0.12.0, a
clean run of every repository gate, and a small number of deliberate behaviour
changes that v0.12.0 requires.

One behaviour changes deliberately. A non-empty configuration selector
(`--config-path` or `VK_CONFIG_PATH`) must now name a readable, valid file in
an enabled format, even when automatic discovery would have found another file.
Previously an unreadable or missing selected file could be suppressed by a
successful automatic candidate; `vk` already rejected a parseable-but-invalid
selected file through an application-owned pre-validation guard. Upstream
v0.12.0 now fails closed for every explicit selector, so the application guard
becomes redundant and is removed. An unset or empty `VK_CONFIG_PATH` selects
nothing and leaves automatic discovery in charge; an empty `--config-path=` is
rejected because the option requires a non-empty path.

After the change, a user can still run:

```sh
vk --repo leynos/vk pr 191
VK_REPO=leynos/vk vk pr 191
printf 'repo = "leynos/vk"\n' > ~/.config/vk/config.toml
vk pr 191
```

and observe the same repository resolution as before. A user who sets
`VK_CONFIG_PATH=/no/such/file.toml` now receives a configuration error instead
of silently reading a different file.

## Constraints

- The upstream user guide and v0.12.0 migration guide are vendored
  byte-for-byte. Their SHA-256 digests must match the values published in issue
  #446. Local notes, link mappings, and suitability decisions live outside the
  vendored copies.
- Historical migration guides already in `docs/` remain untouched.
- The application keeps the `toml`, `json5`, and `yaml` feature forwards in
  `Cargo.toml`, keeps `ortho_config`'s default features enabled, and keeps the
  optional `unstable-rest-resolve` feature.
- No new runtime dependency is introduced. `serde_norway` remains a
  development-only dependency for workflow-contract tests.
- Tests must not mutate the process environment or working directory. Use
  `ortho_config::MapEnv` or a child process configured with `Command::env`.
- The application's public CLI, exit statuses, stdout/stderr contracts, and
  localized output behaviour are preserved. The only intended diagnostic change
  is the fail-closed explicit-selector policy described above.
- Source files stay within the 400-line repository limit, and every module
  keeps its module-level documentation.
- `Cargo.lock` is updated with targeted Cargo operations rather than an
  unrestricted graph refresh.
- The compiler pin (`nightly-2026-12-01`) and the repository's lack of a
  declared MSRV are retained. Upstream declares Rust 1.89.0, which the pinned
  nightly satisfies. The pin is changed only if a gate proves it necessary.
- Merge is authorized by the task. Publication of a release is not.

## Tolerances (exception triggers)

Budgets exclude this ExecPlan file and the two byte-for-byte vendored upstream
documents. The vendored documents are identified by SHA-256 and are not edited
after import. Counts compare the implementation branch with its merge base
(`adb42d8d7a`, the surveyed default-branch commit) and measure net lines
(additions minus deletions) unless stated otherwise.

- Files: stop and escalate if more than 14 non-ExecPlan, non-vendored files
  change.
- Code: stop and escalate if code changes exceed 300 net lines, counting
  `src/`, `tests/`, `graphql/`, and executable Makefile recipe changes.
- Configuration: stop and escalate if configuration changes exceed 60 net
  lines, counting `Cargo.toml`, `Cargo.lock`, and CI workflow YAML.
- Documentation: stop and escalate if repository-authored documentation
  changes exceed 450 net lines, excluding the ExecPlan and vendored upstream
  documents.
- Dependencies: stop and escalate if a dependency other than the OrthoConfig
  family must change.
- Interface: stop and escalate if a public API change beyond removing the
  private `config_loader` pre-validation helpers is required.
- Iterations: stop and escalate if a single gate still fails after three
  attempted fixes, or if the same failure has no plausible cause after two
  diagnostic cycles.
- Time: stop and escalate if a single milestone (other than waiting for a
  shared compile-admission queue) exceeds four hours.
- Ambiguity: stop and present options if two interpretations of the
  upstream contract would produce materially different user-visible behaviour.

There is no comparable repository history for a v0.11-to-v0.12 budget. The
closest historical plan, `docs/execplans/adopt-ortho-config-v0-8-0.md`, treated
documentation replacement and a handful of source/tests edits as one migration;
its budget was not numerically recorded. The estimates above are therefore
anchored on the surveyed surface: four derives, one generic test helper, one
loader module with two helpers, and about ten configuration tests.

## Risks

- Risk: the fail-closed selector policy changes user-visible behaviour for a
  missing or unreadable `VK_CONFIG_PATH`. Severity: medium. Likelihood: high
  (it is the upstream contract). Mitigation: document it in the user guide and
  README, and pin it with application-level regression tests that show the
  error even when a valid automatic candidate exists.
- Risk: `RequiredConfigSchema` is a new bound on typed subcommand loaders and
  breaks the generic test helper. Severity: low. Likelihood: high. Mitigation:
  add the bound to the helper's `where` clause; the derived types already
  implement it.
- Risk: v0.12.0's declarative merge changes alias supersession, append-vector
  ordering, and null resets. Severity: medium. Likelihood: medium. Mitigation:
  add focused tests against the application's own `PrArgs`/`GlobalArgs` types
  and retain the existing precedence suites.
- Risk: the imported v0.12.0 user guide contains relative links whose targets
  do not exist in this repository. Severity: low. Likelihood: high. Mitigation:
  record a link mapping in this plan and in `docs/contents.md`; keep the
  vendored bytes unchanged.
- Risk: format-specific tests pass only with `--all-features`, while CI also
  compiles narrower feature sets. Severity: medium. Likelihood: medium.
  Mitigation: gate format tests with `#[cfg(feature = "...")]` and run
  `cargo check` for the default, no-default, and individual/combined format
  feature sets.
- Risk: the shared compile-admission pool is saturated, so gates queue for a
  long time. Severity: low. Likelihood: high. Mitigation: run gates
  sequentially through the repository runner, allow long timeouts, and never
  start a second build to "help".

## Progress

- [x] (2026-12-05) Reconnaissance: read `AGENTS.md`, repository docs, upstream
  v0.12.0 migration guide and changelog, v0.11.0/v0.12.0 crate sources.
- [x] (2026-12-05) Branch renamed and Lody session linked from issue #446.
- [x] (2026-12-06) Baseline gates recorded with compiler identity, test counts,
  skips, feature combinations, and failures. `make check-fmt` passed; Clippy
  and rustdoc passed; the completed test binaries reported 365 passed, 0
  failed, and 1 ignored. The remaining baseline test targets are recorded as
  unavailable because the stopped baseline run could not clear the host-wide
  build queue.
- [x] (2026-12-05) `EP-M1` ExecPlan committed and upstream documents imported
  with verified SHA-256 (commit `030826b`).
- [x] (2026-12-05) Repository-authored documentation updated for the v0.12.0
  selector policy (commit `8300b39`); final Markdown gates run with `EP-M4`.
- [x] (2026-12-06) `EP-M2` Dependency graph resolves OrthoConfig 0.12.0 and the
  crate compiles with the new bounds. The targeted lockfile update changed only
  the three OrthoConfig packages; `cargo check --all-targets --all-features`
  passes with only the pre-existing unused-dependency warnings.
- [x] (2026-12-06) `EP-M3` Selector fail-closed behaviour and merge semantics
  pinned by regression tests; configuration format coverage added. Focused
  results: 17 loader unit tests, 5 declarative-merge tests, 1 required-value
  test, 3 child-process configuration tests, 13 subcommand-merge tests, and 14
  precedence tests all pass. The documented hidden `--config-path` option is
  now reachable from the public CLI.
- [x] (2026-12-06) CodeRabbit assessment follow-up: explicit selectors now
  supply each subcommand's `[cmds.<name>]` section too; selector extraction
  stops at `--`; empty-selector guidance distinguishes an empty environment
  value from an empty CLI value; and the format evidence covers
  selected-subcommand values plus the YAML scalar matrix. Focused
  `config_loader` tests grew to 32 on the default and JSON5 feature sets and 35
  with YAML. Process precedence tests grew to 9 and all pass.
- [x] (2026-12-06) CodeRabbit agent review follow-up: joined selectors whose
  path is not valid Unicode are preserved by comparing encoded bytes; the
  option-development procedure no longer asks contributors to edit the imported
  guide; the alias-supersession cases cover both spelling directions with
  `true` and `false` higher values; and the documentation index points
  navigation at the immutable upstream guides while retaining the local copies
  for search and provenance.
- [x] (2026-12-06) Second CodeRabbit review round: environment and CLI array
  values replace selected-file arrays, matching the automatic loader's
  precedence; the missing-selector process tests share an `rstest` fixture.
- [x] (2026-12-06) Original-issue reassessment follow-up: added process tests
  for help, version, and configuration failure (exit status, streams,
  credential sentinel, and no request), disabled-format selector failures,
  successful selected-file subcommand runs for both selector spellings with
  environment and CLI precedence, simultaneous-selector characterisation, and
  Windows-only anchoring tests for the subcommand adapter. Corrected the
  delivery record to distinguish #446's maintainer-merge wording from the
  operator's separate merge instruction. The Windows-only subcommand anchoring
  tests are compiled only on Windows; this Linux host and CI do not provide a
  Windows runner, so their execution remains an evidence limitation.
- [x] (2026-12-06) Third review round: named `rstest` output cases for the
  executable boundary, singleton environment filters replacing lower arrays,
  the selected-chain versus automatic-discovery vector semantics documented in
  the user guide, and the migration-guide index entry pointed at the pinned
  upstream guide.
- [x] (2026-12-06) Fourth review round: drive-relative Windows selectors are
  rejected, and a rooted selector is rejected only when the joined result
  remains unanchorable; higher layers replace lower collection values in scalar
  and array forms, the test stub joins its worker on drop, and help/version
  cases cover both absent and sentinel credentials.
- [x] (2026-12-06) Assessment follow-up: corrected the plan opening so issue
  #446's maintainer-merge wording and the operator's separate merge instruction
  are distinct. A Windows CI lane is not admissible because the repository's
  workflow contracts require every pull-request lane to use the hosted Linux
  runner pair and forbid suite runs outside coverage, so the Windows-only tests
  remain an execution limitation.
- [x] (2026-12-06) Pre-merge follow-up: added the vk v0.6.0 migration guide,
  generated `proptest` cases for argv extraction and declarative layer
  ordering, a `trybuild` compile-fail fixture for the `RequiredConfigSchema`
  subcommand bound, and the matching developer-guide passage.
- [x] (2026-12-06) Final gates on the follow-up: `make check-fmt`, `make lint`,
  `make test`, `make markdownlint`, `make nixie`,
  `make test-workflow-contracts`, and `make test-unstable-rest-resolve` pass.
  `make test` reports 19 binaries, 707 passed, 0 failed, and 1 ignored. The
  four no-default/format feature test combinations pass with 38, 37, 40, and 39
  loader tests respectively. CodeScene reports no issues in the changed
  migration modules.
- [x] `EP-M4` README, user guide, design, developer guide, and contents index
  verified; all gates green.
- [ ] `EP-M5` Draft PR opened, CodeRabbit concerns cleared, CI green, PR merged
  at equilibrium.
- [ ] Post-merge verification and retrospective recorded.

## Surprises & discoveries

- Observation: the initial `cargo tree -i ortho_l10n --locked` query returned
  no reverse tree, yet `ortho_config`'s own manifest names `ortho_l10n` as a
  normal dependency. Evidence: `Cargo.lock` records the dependency edge, while
  the first query produced no output before the package cache lock cleared.
  Impact: verify the reverse tree again after the targeted lockfile update
  rather than treating the empty first result as an unreachable package.
- Observation: `config_loader.rs` pre-validates `VK_CONFIG_PATH` itself because
  v0.11.0 discovery treated an environment selector as optional. v0.12.0 makes
  the same selector required, so the guard and its path-anchoring helper are
  redundant. Evidence: v0.12.0 `derive/load_impl/discovery.rs` adds every
  configured `env_var` through `ConfigDiscoveryBuilder::env_var`, and the
  v0.12.0 changelog states that a non-empty selector is now a required
  candidate.
- Observation: a rust-analyzer `cargo check --workspace` held this worktree's
  target-directory lock for about forty minutes during the baseline gates, so
  the baseline `cargo doc` and Whitaker steps waited outside the admission
  queue. Evidence: `lsof target/debug/.cargo-lock` named the rust-analyzer
  `cargo check` process, and admission reported itself healthy throughout.
  Impact: future gate runs may wait on the same exclusive lock; this is host
  contention, not a migration failure, and no process was killed.
- Observation: the host stayed heavily oversubscribed for hours, with load
  averages between roughly 30 and 130 and 200 to 370 queued compiler requests.
  Evidence: repeated `build-limits-status` output reported a healthy supervisor
  with four held slots and hundreds of waiters from unrelated worktrees.
  Impact: build and test timings in this plan reflect queueing, not compilation
  cost. Queued gates were allowed to wait; no other agent's process was touched.
- Observation: the first full lint run failed on
  `clippy::doc_markdown` for the bare `OrthoConfig` name in the new
  `Cli::config_path` doc comment. Backticking the crate name is the documented
  fix; the corrected source is covered by the rerun.
- Observation: CodeScene flagged code duplication and string-heavy arguments in
  the new test modules, and Whitaker rejected `std::fs::create_dir`. The tests
  were collapsed into table-driven cases, the file name and contents were
  grouped in a typed `TestFile`, and the directory fixture uses `cap-std`.
  `cs check` now reports 10.00 for each changed module.
- Observation: the automatic subcommand merge path uses `Figment` (replace
  semantics for arrays), while the global loader and the new selector-aware
  subcommand adapter use declarative `merge_from_layers` (append semantics).
  The selected file's `extends` chain therefore appends vectors
  lower-layer-first, while the no-selector path keeps upstream's replace
  semantics; environment and CLI arrays replace lower arrays in both paths.
  This is a deliberate, documented difference for `extends` chains only: the
  global loader must accumulate a chain, and the selected subcommand adapter
  reuses one declarative merge for file, environment, and CLI layers. Evidence:
  `ortho_config::subcommand::injected_env` builds a `Figment`, while
  `config_loader.rs` and `config_loader/subcommand.rs` call `merge_from_layers`.

## Decision log

- D1. Decision: adopt the v0.12.0 fail-closed explicit-selector policy and
  remove `validate_explicit_config_path`/`explicit_config_path` from
  `src/config_loader.rs`. Rationale: the migration guide and changelog make the
  selector required, and the application guard can no longer preserve its old
  "missing file is tolerated" behaviour because discovery itself now errors.
  Keeping the guard would duplicate a file read and retain a path-anchoring
  rule that contradicts v0.12.0's `Path::is_absolute()` contract. The issue
  explicitly asks that an invalid explicit selector fail even when a valid
  automatic candidate exists. Date/Author: 2026-12-05, implementation agent.
- D2. Decision: keep `ortho_config` default features enabled and keep the
  existing `toml`, `json5`, and `yaml` feature forwards. Rationale: upstream's
  default features carry `serde_json` and `toml`; the repository has always
  relied on them, and the migration task requires preserving intentional
  feature choices. Disabling defaults is unnecessary and risks removing the
  JSON support the merge machinery needs. Date/Author: 2026-12-05,
  implementation agent.
- D3. Decision: do not add `rust-version` to `Cargo.toml`.
  Rationale: ADR-0001 records that `vk` no longer declares an MSRV, and the
  pinned nightly exceeds upstream's 1.89.0 floor. The task permits retaining
  the current posture. Date/Author: 2026-12-05, implementation agent.
- D4. Decision: leave the `unstable-rest-resolve` feature and its CI job
  unchanged. Rationale: the feature is orthogonal to configuration, and the
  task requires preserving it while running its gate. Date/Author: 2026-12-05,
  implementation agent.
- D5. Decision: expose the documented hidden `--config-path` option on the
  outer `Cli` parser. Rationale: `config_loader` already preserved the
  generated selector from the process arguments, and the README and user guide
  already promised the flag, but the outer parser rejected it, leaving the
  internal selector unreachable from the binary. Issue #278 explicitly requires
  both `--config-path` syntaxes to survive global-argument extraction. The
  option is hidden, optional, and does not alter existing invocations.
  Date/Author: 2026-12-06, implementation agent.
- D6. Decision: apply explicit selectors to subcommand configuration through
  `config_loader::subcommand`. Rationale: v0.12.0's subcommand path discovery
  has no selector hook, so a selected file could supply `repo` while its
  `[cmds.pr]` table was ignored. The adapter composes the selected file chain's
  focused sections, the environment layer, and the CLI layer with
  `MergeComposer` and the derive-generated `merge_from_layers_with_program`,
  keeping the selected file above automatic discovery but below environment and
  CLI values. Without a selector the upstream loader is unchanged. Date/Author:
  2026-12-06, implementation agent.
- D7. Decision: stop selector extraction at `--`. Rationale: arguments after
  the terminator are positional file filters and may legitimately begin with
  `--config-path`. Extracting them as selectors made a literal filter select a
  missing file. Date/Author: 2026-12-06, implementation agent.
- D8. Decision: distinguish an empty `VK_CONFIG_PATH` from an empty
  `--config-path=` in user-facing guidance. Rationale: v0.12.0 treats an empty
  environment selector as "select nothing", while an empty required path is a
  validation error; the previous wording collapsed both cases under automatic
  discovery. Date/Author: 2026-12-06, implementation agent.

## Outcomes & retrospective

Pending completion.

## Context and orientation

The repository is a single Rust crate (`vk`, edition 2024, no declared MSRV)
built and tested with `rustc 1.102.0-nightly (75a3786af 2026-11-30)` and
`cargo 1.102.0-nightly (39eba940b 2026-11-27)` at commit `da6fe28` on branch
`session/c3b43620` before renaming. The inspected default-branch baseline is
`adb42d8d7a`.

Configuration ownership:

- `src/cli_args.rs` defines `GlobalArgs`, `PrArgs`, `IssueArgs`, and
  `ResolveArgs`. All four derive `clap::Parser`, `serde` traits, and
  `ortho_config::OrthoConfig` with `#[ortho_config(prefix = "VK")]`. `PrArgs`
  owns the append-vector field `files` and the aliased boolean `show_outdated`
  (`alias = "include_outdated"`). `ResolveArgs.reference` is a required
  `String`; the other `reference` fields are `Option<String>`.
- `src/main.rs` parses the outer `Cli`, calls
  `config_loader::load_global_args_without_cli_overrides()`, merges the parsed
  global CLI values with `GlobalArgs::merge`, then calls `load_and_merge()` from
  `ortho_config::SubcmdConfigMerge` on each subcommand struct. Configuration
  failures become `VkError::Config` and exit with status 1; authentication and
  missing-comment failures keep statuses 2 and 3.
- `src/config_loader.rs` is the application-owned adapter around the generated
  composition. It filters process arguments down to the generated
  `--config-path` selector, composes layers with
  `GlobalArgs::compose_layers_from_iter_with_env`, drops an empty/null CLI
  layer that would otherwise flatten grouped values, prepends
  `GlobalArgs::default()`, and merges with `GlobalArgs::merge_from_layers`. It
  also currently pre-validates `VK_CONFIG_PATH` with
  `ortho_config::file::load_config_file`.
- `src/auth.rs`, `src/commands.rs`, and `src/environment.rs` consume
  `ortho_config::{EnvSource, ProcessEnv}` for injected environment access.
  `src/auth.rs` and `src/commands.rs` are outside the migration's behavioural
  scope except that their types must still compile against v0.12.0.
- `tests/cli_args_merge.rs`, `tests/subcommand_merge.rs`, and
  `tests/subcommand_precedence_process.rs` cover subcommand precedence with
  injected `MapEnv` and child processes. `tests/support/subcommand.rs` is the
  only generic wrapper around `SubcmdConfigMerge`; it needs the new
  `RequiredConfigSchema` bound. `tests/support/env.rs` builds the injected
  environment and pins the working directory.
- `src/config_loader/tests.rs` covers clean defaults, a CLI `--config-path`
  override, a broken explicit file, relative-selector anchoring, empty
  selectors, and an unreadable working directory.
- `tests/config_errors.rs` covers the broken `VK_CONFIG_PATH` child-process
  diagnostic. `tests/auth.rs` exercises token precedence with a config file.

### Prior rollout reconciliation

Issues [#278](https://github.com/leynos/vk/issues/278) and
[#351](https://github.com/leynos/vk/issues/351) remain open at the surveyed
baseline. Their applicable outstanding items are carried into this migration:

- #278's README version drift is fixed in `EP-M4`.
- #278's explicit-file protection is replaced by upstream's fail-closed
  selector policy in `EP-M3`. The old missing/empty tolerance for
  environment-selected paths cannot survive v0.12.0: a non-empty selector is
  now required. Issue #446 and the imported migration guide authorize that
  deliberate policy change; the user, design, and developer guides record it.
  An unset or empty environment selector still selects nothing, while an empty
  CLI selector is rejected. A selector now also supplies each subcommand's
  `[cmds.<name>]` section and replaces automatic file discovery.
- #278's format coverage is added in `EP-M3` with TOML, JSON5, and YAML 1.2
  fixtures for both global and selected-subcommand values, the
  `yes`/`no`/`on`/`off` string and `true`/`false` boolean distinctions, and
  duplicate-key rejection. The feature matrix runs the tests, not only
  `cargo check`.
- #278's hermetic-test requirement is already met by the injected `MapEnv`
  fixtures; the new tests follow the same rule and add no process mutation.
- #351's dependency-graph, compiler identity, documentation provenance, and
  validation-evidence requirements map to `EP-M2`, `EP-M4`, and `EP-M5`.
- #351's v0.10-specific metadata, IR 1.1, and generated-documentation items do
  not apply: this repository builds no `DocMetadata`, `AgentContext`,
  documentation IR, `cargo-orthohelp` invocation, or Fluent catalogue. `EP-M4`
  records that assessment rather than adopting unused capabilities.
- #446 also says to leave merge and release to the maintainer. The operator's
  execution instruction separately authorizes the agent to merge this PR once
  it reaches equilibrium; no release or publishing step is performed.

### Migration-guide applicability

| Guide section           | Applies   | Handling                                                                                                |
| ----------------------- | --------- | ------------------------------------------------------------------------------------------------------- |
| Update dependencies     | yes       | `Cargo.toml` requires 0.12.0; targeted lockfile update                                                  |
| Nested environment keys | no        | no nested configuration structs or manual `CsvEnv` composition                                          |
| CLI and key precedence  | partly    | no Clap defaults; alias and declarative vector rules are tested                                         |
| Missing required values | yes       | derived schema; report order and routes tested with a probe                                             |
| Subcommand bounds       | yes       | `RequiredConfigSchema` added to the generic test helper                                                 |
| Explicit selectors      | yes       | fail-closed policy and subcommand propagation adopted, documented, and tested                           |
| Windows path shapes     | inherited | upstream anchoring retained; the subcommand adapter anchors injected selectors, with Windows-only tests |
| Deep `extends` chains   | no        | no maintained deep chain; the upstream 64-file limit applies                                            |
| Nested `cli(...)` keys  | no        | no nested CLI attributes or spelling opt-outs                                                           |
| Metadata construction   | no        | no `DocMetadata`, `AgentCommand`, or documentation IR                                                   |
| Roff helpers            | no        | no `cargo-orthohelp` use                                                                                |
| Generated documentation | no        | no man pages, agent context, schemas, or localized summaries                                            |
| New capabilities        | no        | per-field parsers, structured output, Fluent isolation, and skill validation are not needed             |

Upstream artefacts:

- The v0.12.0 annotated tag object is
  `33317381aeab22b4639aa1733658b1c23e2baa2a`; it peels to commit
  `00d273c3bf3fa0b8009195c67be354df907c4a41`.
- `docs/users-guide.md` at that commit has SHA-256
  `cf9bfb6f8d1b51a6153cca43d1c3b11d1ce9078a62e1163e7d889772bd5e7eaf`.
- `docs/v0-12-0-migration-guide.md` at that commit has SHA-256
  `1df1d8a62835f0208af65ea88121fb4c6a8a2c174bfe1e8a679077a9d77447e1`.
- `CHANGELOG.md` at that commit has SHA-256
  `e900c3409a2533af6abe1e2082bd863e3b88b10d7e34c64213de13bfb3e9e591` and
  records the 0.12.0 changes summarized below.

A scratch-directory preview of `cargo update -p ortho_config --precise 0.12.0`
against the surveyed lockfile changed exactly three packages, each by version
and checksum only; no dependency list changed:

```plaintext
ortho_config        0.11.0 -> 0.12.0
ortho_config_macros 0.11.0 -> 0.12.0
ortho_l10n          0.11.0 -> 0.12.0
```

Relative links in the imported files map as follows:

- `users-guide.md#...` maps to `ortho-config-users-guide.md#...`.
- `v0-12-0-migration-guide.md#...` maps to
  `ortho-config-v0-12-0-migration-guide.md#...`.
- Any other relative path under `docs/` maps to
  `https://github.com/leynos/ortho-config/blob/00d273c3bf3fa0b8009195c67be354df907c4a41/docs/<path>`.
- A `../` path maps to the same commit URL with the leading `../` removed,
  for example `../CHANGELOG.md`, `../README.md`, `../examples/`, and
  `../ortho_l10n/`.

Gate commands are defined in `Makefile`:

- `make check-fmt`: `cargo fmt --all -- --check` and
  `mdtablefix --check --git --include-untracked --wrap --renumber --breaks
  --ellipsis --fences`.
- `make lint`: `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="--cfg docsrs -D warnings" cargo doc --no-deps`, and the
  Whitaker Dylint suite on the LLVM backend.
- `make test`: `cargo fetch --locked --target ...`, a `--no-run` build, the
  `graphql_codegen_ui` trybuild test, then
  `cargo test --all-targets --all-features`.
- CI additionally runs `make test-workflow-contracts`, Markdown lint, coverage
  with a ratchet, `make lint-clippy` with only `unstable-rest-resolve`, and
  `make test-unstable-rest-resolve`.
- Fresh Markdown is also checked by `markdownlint-cli2` and Mermaid diagrams by
  `nixie`.

### Baseline gate record

The pre-migration baseline was inspected at the surveyed default-branch commit
`adb42d8d7a` and run at the worktree commit `da6fe28` with the compiler
identity recorded above:

- `make check-fmt`: exit 0; 20 Markdown files unchanged before the import, 22
  after the repository-authored updates.
- `make lint`: Clippy completed after 48 minutes 20 seconds with two
  pre-existing Cargo manifest warnings (unused dependencies `base64` and
  `diffy`). Rustdoc completed and generated `target/doc/vk/index.html`.
  Whitaker's build completed, but the baseline agent was stopped before it
  recorded a final Whitaker status; the migrated tree reruns the same gate.
- `make test`: the completed binaries reported 365 passed, 0 failed, and 1
  ignored. The ignored case is `pr_basic::e2e_pr_42`, which requires a recorded
  network transcript. The run then spent over an hour rebuilding the trybuild
  fixture behind the host-wide admission queue, so the trybuild result and the
  later test binaries are recorded as an unavailable baseline check rather than
  a pass or failure. The trybuild target contains one test
  (`rejects_unknown_graphql_fields`) and is exercised again by the migrated
  gates.

The baseline feature set is the Makefile's `--all-features` for lint and test,
plus CI's `unstable-rest-resolve` feature job. No declared MSRV exists; the
pinned nightly is the tested compiler.

## Conformance basis

Upstream revision: `leynos/ortho-config` tag `v0.12.0`, commit
`00d273c3bf3fa0b8009195c67be354df907c4a41`. There is no governing Terms of
Reference or technical-design document for this repository's OrthoConfig
adoption. The issue text and the imported migration guide are the authoritative
requirements. The repository design reference is `docs/vk-design.md`; the
working conventions are `AGENTS.md` and `docs/developers-guide.md`.

Requirements extracted from the issue and upstream guide:

- `REQ-DEP`: Declared and resolved OrthoConfig packages are 0.12.0; existing
  features and all maintained lockfiles are aligned; transitive copies are
  attributed to the owning dependency.
- `REQ-DOC`: The two upstream documents are imported byte-for-byte from the
  immutable commit, with source/destination paths and SHA-256 recorded; earlier
  guides are retained; relative-link mappings are recorded.
- `REQ-SELECTOR`: A non-empty explicit selector must load or fail even when an
  automatic candidate loads; an unset or empty environment selector selects
  nothing, while an empty CLI selector is rejected; automatic candidates remain
  optional.
- `REQ-BOUND`: Typed subcommand loaders and generic wrappers carry
  `RequiredConfigSchema`.
- `REQ-PRECEDENCE`: Layered defaults, files, environment, and explicit CLI
  values retain precedence; explicit CLI values equal to a default still win;
  Serde aliases, append-vector ordering, and null resets behave as documented.
- `REQ-ERRORS`: Missing required values surface as
  `OrthoError::MissingRequiredValues` with ordered paths and usable routes;
  existing `VkError` mapping and exit statuses are preserved.
- `REQ-NOOP`: Nested `CsvEnv` keys, Windows path anchoring, the 64-file
  `extends` limit, metadata/roff APIs, generated documentation, Fluent
  isolation, per-field environment parsers, and structured output are assessed
  and recorded as not applicable or not adopted with reasons.
- `REQ-FORMATS`: TOML, JSON5, and YAML configuration behaviour is exercised
  through the application loader, including YAML 1.2 scalar semantics and
  duplicate-key rejection.
- `REQ-GATES`: Formatting, lint, unit, behavioural, integration, documentation,
  Markdown, Mermaid, and CI feature/target gates run on the migrated graph; the
  baseline and migrated inventories are compared.
- `REQ-DELIVERY`: A focused draft PR carries provenance, dependency evidence,
  behavioural decisions, regression tests, exact commands, and results; the PR
  reaches equilibrium, CI is green, and it is merged.

Trace links:

```plaintext
REQ-DEP     -> EP-M2 -> Cargo.toml, Cargo.lock, cargo tree/metadata evidence
REQ-DOC     -> EP-M1 -> docs/ortho-config-users-guide.md,
                        docs/ortho-config-v0-12-0-migration-guide.md,
                        sha256sum evidence, docs/contents.md
REQ-SELECTOR-> EP-M3 -> src/config_loader.rs,
                        config_loader::tests::*,
                        tests/config_errors.rs
REQ-BOUND   -> EP-M2 -> src/main.rs, tests/support/subcommand.rs
REQ-PRECEDENCE -> EP-M3 -> tests/cli_args_merge.rs,
                            tests/subcommand_merge.rs,
                            config_loader::tests::*
REQ-ERRORS  -> EP-M3 -> config_loader::tests::*,
                        child-process configuration_error tests
REQ-NOOP    -> EP-M4 -> docs/vk-design.md, docs/developers-guide.md,
                        docs/users-guide.md
REQ-FORMATS -> EP-M3 -> config_loader::tests::*
REQ-GATES   -> EP-M4/EP-M5 -> make check-fmt, make lint, make test,
                              make markdownlint, make nixie, feature checks, CI
REQ-DELIVERY-> EP-M5 -> draft PR, CodeRabbit, GitHub Actions, merge commit
```

## Verification plan

### Abstract model

A configuration load reads an ordered set of layers. The lowest layer is the
application default; then discovered files in ancestor-first order; then the
environment; then explicitly parsed command-line values. A layer is a partial
JSON object. Merge is left-to-right, so a later layer wins for scalars. For an
append-strategy vector within a file chain or global declarative merge,
elements are concatenated with lower-layer elements first, and a JSON `null` in
a higher layer resets the accumulated vector to empty. In the selector-aware
subcommand loader, environment and CLI arrays are complete selections and
replace arrays from lower layers. A Serde alias is an alternative spelling for
one field; a later layer's alias spelling supersedes an earlier layer's
canonical spelling rather than creating a duplicate key.

Discovery has one explicit selector per source (`--config-path` on the command
line, `VK_CONFIG_PATH` in the environment) plus automatic candidates. A
selector is a required candidate when non-empty; automatic candidates are
optional. The first automatic candidate decides precedence, but every required
candidate must load. An unset or empty environment selector is absent, not
required; an empty CLI selector is rejected.

The application transform is: parse `Cli`, compose global layers with only the
selector preserved, merge global defaults and layers, merge parsed global CLI
values on top, then merge each subcommand's configuration and CLI values.
Errors become `VkError::Config` before any network request.

### Invariants and lemmas

- `INV-SELECTOR`: For every non-empty explicit selector `p`, a load either
  reads a file at `p` successfully or returns a configuration error; success
  cannot be produced by an automatic candidate alone. `L-SELECTOR-MISSING` and
  `L-SELECTOR-INVALID` establish the two failure shapes.
- `INV-OPTIONAL`: An unset or empty environment selector contributes no
  required candidate, so a valid automatic candidate still loads; an empty CLI
  selector is rejected.
- `INV-PRECEDENCE`: For each tier pair (default < file, file < environment,
  environment < CLI), a higher-tier scalar replaces a lower-tier scalar. The
  equal-to-default rule is not applicable because these types declare no Clap
  default values.
- `INV-COLLECTION`: Within a file chain or global declarative merge, an append
  vector accumulates lower layers first and a null reset removes all earlier
  elements. In the selector-aware subcommand loader, environment and CLI arrays
  replace lower-layer arrays rather than accumulating.
- `INV-ALIAS`: Supplying one accepted spelling in a lower layer and another in
  a higher layer yields the higher layer's value without a duplicate-field
  error.
- `INV-REQUIRED`: A typed loader whose required field is absent after merging
  returns `OrthoError::MissingRequiredValues`; the application's existing
  `VkError::Config` mapping turns that into a configuration error before any
  network request.
- `INV-FORMAT`: For each enabled format, an equivalent document produces the
  same loaded value through `VK_CONFIG_PATH`.
- `L-FEATURES`: Every supported feature combination compiles, and format tests
  only run when their provider is enabled.

### Axioms (trusted, not verified here)

- Upstream v0.12.0 implements its documented selector, merge, alias, and
  required-value contracts. This plan verifies the application's use of those
  interfaces, not OrthoConfig's internal correctness.
- `clap` parses the unchanged CLI grammar as before.
- The host's filesystem and `tempfile` provide ordinary file semantics.
- GitHub is reachable for CI and CodeRabbit; failures there are reported rather
  than simulated.

### Verification obligations

| Obligation             | Method                                                                                                       | Artefact                                               | Evidence                                                                        | Non-vacuity                                                                                        |
| ---------------------- | ------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------ | ------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| `INV-SELECTOR` missing | Unit test through the application loader with an injected `MapEnv` and a valid automatic `.vk.toml`          | `src/config_loader/tests.rs`                           | Load returns `Err` naming the missing selector; pre-migration code returns `Ok` | The test writes a valid fallback and proves it is not used                                         |
| `INV-SELECTOR` invalid | Unit test with a malformed selected file and a valid fallback                                                | `src/config_loader/tests.rs`                           | Load returns `Err`; fallback value is absent                                    | Pre-migration guard also fails, so add the missing-selector case for the new behaviour             |
| `INV-OPTIONAL`         | Unit tests for unset and empty environment selectors with a valid automatic file, plus an empty CLI selector | `src/config_loader/tests.rs`                           | Environment states load the automatic value; empty CLI returns `Err`            | Both environment states and the CLI rejection are exercised                                        |
| `INV-PRECEDENCE`       | Existing `rstest` precedence tables; an alias-spelling case through the subcommand loader                    | `tests/cli_args_merge.rs`, `tests/subcommand_merge.rs` | Merged values match expectations                                                | Each tier pair has a different value; the alias case uses a distinct spelling                      |
| `INV-COLLECTION`       | Declarative-layer tests on `PrArgs` with file then environment arrays and a null reset                       | `tests/declarative_merge.rs`                           | Order is file-then-environment; null yields empty                               | The pre-change implementation would fail the ordering/duplicate expectations                       |
| `INV-ALIAS`            | Declarative-layer tests using `include_outdated` and `show_outdated` in both directions                      | `tests/declarative_merge.rs`                           | Higher layer's value wins                                                       | Distinct spellings, distinct values                                                                |
| `INV-REQUIRED`         | Probe type with two required fields loaded through `merge_from_layers`                                       | `tests/required_values.rs`                             | `MissingRequiredValues`; declaration order; CLI and environment routes          | Both fields are genuinely absent and ordered in the report                                         |
| `INV-FORMAT`           | Loader tests for TOML, JSON5, YAML, YAML 1.2 scalars, and duplicate keys                                     | `src/config_loader/tests.rs`                           | Same `repo` value per format; duplicates error                                  | Each test names a distinct file and a distinct value                                               |
| `L-FEATURES`           | `cargo check` for default, no-default, each format, and combined formats                                     | command logs                                           | Exit status 0 for each                                                          | Each command's feature list is printed                                                             |
| `REQ-ERRORS`           | Child-process `vk` tests with broken and missing selected files                                              | `tests/config_errors.rs`                               | Exit status 1, stderr contains `configuration error` and the path               | The selector is non-empty; the existing precedence suite proves merge failures make no API request |
| `REQ-GATES`            | `make check-fmt`, `make lint`, `make test`, `make markdownlint`, `make nixie`, CI                            | logs under `/tmp`                                      | All exit 0; counts compared with baseline                                       | Baseline and migrated runs use identical commands                                                  |

No proof tool is selected: the contracts are finite input/state combinations
owned by third-party merge code, and the application-specific obligations are
observable through unit and child-process tests. This is proportionate; Kani or
Verus would either restate the upstream library or add artificial proof
obligations to integration glue.

## Milestones

### EP-M1: Documentation import and plan

End state: this ExecPlan is committed; the upstream user guide replaces
`docs/ortho-config-users-guide.md`; the v0.12.0 migration guide is added as
`docs/ortho-config-v0-12-0-migration-guide.md`; both SHA-256 values are
verified; `docs/contents.md` indexes them and records the relative-link mapping.

Acceptance: `sha256sum` prints the two expected digests; `mdtablefix --check`
accepts both files; `git diff --stat` shows only the intended documentation
files.

### EP-M2: Dependency alignment and compile

End state: `Cargo.toml` requires `ortho_config = "0.12.0"`; targeted Cargo
updates resolve `ortho_config`, `ortho_config_macros`, and any reachable
`ortho_l10n` at 0.12.0; `cargo tree -i` and `cargo metadata` confirm the graph;
the test generic carries `RequiredConfigSchema`;
`cargo check --all-targets --all-features` passes.

Acceptance: the graph commands print 0.12.0 for every reachable OrthoConfig
package, no duplicate 0.11.0 copy remains, and the check exits 0.

### EP-M3: Behavioural tests and selector policy

End state: `src/config_loader.rs` relies on upstream fail-closed discovery and
no longer pre-validates; the obsolete helpers and their tests are removed; new
tests pin missing/invalid selectors, optional/empty selectors, aliases, append
ordering, null resets, required values, and TOML/JSON5/YAML loading.
`tests/support/subcommand.rs` compiles with the new bound.

Acceptance: the focused tests pass, the fail-closed test fails against the
pre-migration source, and `make test` passes.

### EP-M4: Documentation and gates

End state: README no longer cites v0.8.0 and explains the selector policy; the
user guide, design document, developer guide, and contents index describe the
v0.12.0 integration accurately; `make fmt` leaves the tree clean; every
repository gate and feature check passes.

Acceptance: `make check-fmt`, `make lint`, `make test`, `make markdownlint`, and
`make nixie` exit 0; the feature matrix checks exit 0; the inventory
comparison is recorded in the PR.

### EP-M5: Delivery and merge

End state: a draft PR titled with `(#446)` and `Closes #446` is open;
CodeRabbit reviews have no unresolved actionable concerns; GitHub Actions is
green; the PR is merged once it reaches equilibrium.

Acceptance: the PR is mergeable, all required checks succeed, and the merge
commit appears on `main`.
