# Developer's guide

This guide is for maintainers and contributors changing `vk`. It records the
current development workflow and links to the design documents that explain the
system in more depth.

## Normative references

Read these documents before changing behaviour or architecture:

- [AGENTS](../AGENTS.md): repository instructions, Rust rules, and quality
  gates.
- [Documentation contents](contents.md): index of long-lived project
  documentation.
- [GitHub API client modernization ADR](adrs/adr-0001-github-api-client-modernisation.md):
  accepted REST and GraphQL client decisions.
- [Octocrab adoption ExecPlan](execplans/adopt-octocrab.md): implementation
  plan for the REST client migration.
- [Repository layout](repository-layout.md): path responsibilities and source
  tree conventions.
- [VK design](vk-design.md): application architecture and behaviour rationale.
- [Documentation style guide](documentation-style-guide.md): Markdown,
  spelling, and document-structure rules.
- [End-to-end testing guide](vk-end-to-end-testing-guide.md): E2E test
  strategy, fixture expectations, and transcript handling.

## Build and validation workflow

Use the Makefile targets as the source of truth for local validation:

```bash
make fmt
make check-fmt
make markdownlint
make nixie
make lint
make test
```

Run commands sequentially. The repository relies on shared Cargo caching, and
sequential execution keeps cache use predictable.

`make lint` depends on Clippy and rustdoc (`make lint-clippy`) and the Whitaker
Dylint suite (`make lint-whitaker`), in no promised order. Install Whitaker with
`whitaker-installer` so that `whitaker` is on `PATH`, and never call
`cargo dylint` directly. The recipe runs the wrapper with
`RUSTFLAGS="-D warnings"` and the LLVM backend selected, so findings fail the
gate. It puts the user's `~/.local/bin` (or `XDG_BIN_HOME`) first on `PATH`. CI
installs it through the shared `install-whitaker` action, pinned to a revision
concordat QG-002 approves, in the `build-test` job. The feature-gated job runs
`make lint-clippy` alone, so the suite runs once per pull request.

Cognitive complexity is not gated by Clippy. Clippy's `cognitive_complexity`
scores code after macro expansion, so it counts branching a macro generated, and
`clippy.toml` does not set `cognitive-complexity-threshold`. Whitaker's
experimental `macro_aware_cognitive_complexity` gates it at
`max_complexity = 9`, CodeScene's ceiling. Clippy's lint never gated this
repository: it is a nursery lint that nothing enabled, so its threshold of 12
applied to nothing. `dylint.toml` opts in with
`[whitaker] experimental = ["macro_aware_cognitive_complexity"]`. Fix a finding
by extracting named helpers, never by raising the threshold.

Use `make fmt` after documentation changes. It formats Rust and Markdown
sources. Review Markdown formatter diffs before committing so footnotes, links,
tables, and code fences still carry the intended meaning.

### Build standard

`.cargo/config.toml` makes the parallel frontend (`-Zthreads=8`) the default
for every build and adds the `mold` linker on Linux, so a bare `cargo build`
takes both. Cargo applies a single `rustflags` source rather than merging them,
and an assigned `RUSTFLAGS` replaces every source, so each source repeats the
frontend flag and the Makefile restates both flags where it assigns `RUSTFLAGS`
(`test`, `typecheck`, `lint-clippy` and the debug build), adding them to any
`RUSTFLAGS` the caller exports (setup-rust exports one in CI). `make release`
adds neither standard flag. The Makefile adds `mold` only when the host and the
compilation target are Linux; a `--target` passed through `CLIPPY_FLAGS` is
invisible to Make, so set `CARGO_BUILD_TARGET` as well when cross-compiling.
The coverage workflow installs `mold` through setup-rust's `install-mold` input
before the steps that run these targets. A local Linux build needs `mold` on the
`PATH` (for example `sudo apt-get install mold`, or your distribution's
package); without it the linker flag stops a linked `cargo build`, and
`RUSTFLAGS` set to an empty value (or `CARGO_BUILD_TARGET` naming a non-Linux
triple) skips it. The `mold` flag also needs a GCC driver of 12.1 or newer;
with an older GCC, upgrade it or select clang as the linker driver with
`CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=clang`.

`make lint-whitaker` runs Whitaker under the toolchain its installer manages,
with `RUSTFLAGS="-D warnings"` and the LLVM backend, so it takes none of the
development standard.

### Cranelift backend support

LLVM is the default backend. Cranelift is an available opt-in: uncomment the
`[profile.dev] codegen-backend` line in `.cargo/config.toml`; the toolchain
component stays installed. The coverage steps select LLVM with
`CARGO_PROFILE_DEV_CODEGEN_BACKEND=llvm`, since `-Cinstrument-coverage` is
LLVM-only, and an inherited `CARGO_PROFILE_*_CODEGEN_BACKEND` still overrides
the default. Cranelift does not run destructors while unwinding, so under it a
test must not depend on a caught panic releasing a guard; assert on a returned
error instead. The estate standard is LLVM, with review due 14 May 2027; see the
[Concordat decision record](https://github.com/leynos/concordat/blob/main/docs/adrs/adr-0004-cranelift-is-not-part-of-the-rust-build-standard.md).

### Development build footprint

The development profile sets `incremental = false` and `debug = 0` in
`Cargo.toml`, so a dev build keeps no incremental state or debug information.
To debug, set `CARGO_PROFILE_DEV_DEBUG=true`; to rebuild incrementally, set
`CARGO_INCREMENTAL=1`. `.cargo/config.toml` also sets
`[unstable] embed-metadata = false`, the native Cargo key for nightlies from
2026-07-31.

## Test expectations

Add or update tests whenever behaviour changes. Use the smallest test layer
that exercises the behaviour:

- Module tests for private helpers and narrow parsing behaviour.
- Integration tests under `tests/` for command-line, configuration, and public
  workflow behaviour.
- End-to-end tests under `tests/e2e/` for externally observable workflows.
- Snapshot tests where output format consistency matters.
- Behavioural scenarios, written in Gherkin in `tests/features/*.feature` and
  bound by `rstest-bdd` and `rstest-bdd-macros` step definitions in
  `tests/watch_bdd.rs` and `tests/watch_bdd/`. Add one when a change alters
  what a user of the binary observes, such as an exit code or a document.

Tests must not change the process environment or working directory. Code that
reads the environment takes an `ortho_config::EnvSource`: production passes
`ProcessEnv`, and tests pass a `MapEnv` (see `resolve_github_token_in` in
`src/auth.rs` and `locale_is_utf8` in `src/commands.rs`). Pin a working
directory with `MapEnv::with_current_dir`. Tests that exercise the binary end
to end set variables on the child with `Command::env`.

## Configuration development

CLI and configuration structures live in [src/cli_args.rs](../src/cli_args.rs).
Global configuration loading lives in
[src/config_loader.rs](../src/config_loader.rs), which preserves configuration
discovery inputs before subcommand parsing.

When adding a user-facing option:

1. Add the field to the relevant argument structure.
2. Define merge and precedence behaviour through `ortho_config`.
3. Add tests for CLI, environment, and file configuration precedence.
4. Update the [User's guide](users-guide.md) when the option affects user
   configuration. The [Ortho Config users' guide](ortho-config-users-guide.md)
   is imported byte-for-byte and must not be edited in place; send upstream
   corrections to `leynos/ortho-config` instead.

Typed subcommand loaders such as `config_loader::load_subcommand_args` and
`load_subcommand_args_with_env` require `ortho_config::RequiredConfigSchema` in
addition to `OrthoConfig`, `Serialize`, `Default`, and `CommandFactory`.
Deriving `OrthoConfig` supplies the schema; a hand-written implementation must
derive or implement `RequiredConfigSchema` before it can use the typed loaders.
The generic test helper in `tests/support/subcommand.rs` carries the same
bound, and `tests/ui/missing_required_schema.rs` pins the compile-time failure.

Explicit configuration selectors fail closed. A non-empty `VK_CONFIG_PATH` or
`--config-path` value must load, even when an automatic candidate exists. Leave
`VK_CONFIG_PATH` unset or empty to use automatic discovery; an empty
`--config-path=` is rejected because the option requires a non-empty path.
`src/config_loader.rs` preserves the generated `--config-path` argument and
filters the empty CLI flatten group, while `ortho_config` v0.12.0 owns the
required-candidate and path-anchoring rules. The outer `Cli` in `src/main.rs`
exposes the hidden, global `--config-path` option so the selector is reachable
before or after the subcommand. Do not reintroduce application-level selector
pre-validation; it duplicates the upstream read and can drift from the upstream
Windows path contract.

`src/config_loader/subcommand.rs` applies the selector to subcommand
configuration. Upstream subcommand discovery reads only automatic candidates,
so the module composes the selected file chain's `[cmds.<name>]` layers with
the environment and CLI layers and merges them through the derive-generated
declarative state machine. A selector replaces automatic file discovery and
keeps environment and CLI precedence. Without a selector the upstream loader
runs unchanged. Selector extraction stops at `--`, so literal arguments after
the terminator cannot select a file.

Configuration tests use `ortho_config::MapEnv` with a pinned working directory,
or a child process configured with `Command::env`. Format-specific tests are
gated with `#[cfg(feature = "json5")]` or `#[cfg(feature = "yaml")]` so the
default, no-default, and individual format feature builds keep compiling.

## API and command boundaries

GitHub API behaviour belongs under [src/api/](../src/api/). Command
orchestration belongs under [src/commands/](../src/commands/), while terminal
rendering belongs under [src/printer/](../src/printer/). Within `commands`,
`commands.rs` exposes the subcommand entry points, `commands/branch.rs` owns
branch and repository auto-detection for `vk pr`, and `commands/output.rs` owns
printing review threads, reviews and banners and detecting a closed output
pipe. The `diff`, `main` and `commands` modules hold their literal patterns as
`Option<Regex>`, with a test that each compiles, and take the pattern as a
parameter where a test must exercise the unavailable case. Keep changes within
the module that owns the behaviour unless a shared abstraction has a clear
reuse policy.

For the one-shot commands, `commands/auth.rs` selects the identity and prepares
the App runtime. `commands/pr.rs` lists review comments and reviews,
`commands/issue.rs` displays an issue, and `commands/resolve.rs` checks message
eligibility before resolving a review thread.

Use the `GraphqlExecutor` port in `src/api/executor.rs` for typed GraphQL
operations shared by those commands. The personal `GraphQLClient` retains its
existing retry policy. The `AppGraphql` adapter in `src/github_app/graphql.rs`
keeps installation tokens inside the metered request path. It sends each
mutation once and reports an uncertain outcome when the response cannot confirm
the effect. Call `run_mutation_as` for writes so the adapter can enforce that
policy.

Extend the binary scenarios in `tests/app_auth_cli/` for changes to identity,
permissions, or mutation handling. Its `support.rs` harness reuses the isolated
`WatchSandbox` and loopback `StubGitHub` from `tests/support/watch/`. Assert
the observed request scope and mutation count as well as CLI output.

Before extracting a helper, port, or abstraction, check whether one already
exists and document the new ownership boundary in the relevant design or
developer document.

The crate-private `api::build_graphql_client` helper in `src/api/client/mod.rs`
is the single constructor for commands that need a `GraphQLClient`. It applies
the supplied transcript path and, if that file cannot be created, emits a
`WARN` event (visible when `RUST_LOG` enables warnings) and falls back to an
unrecorded client. With personal authentication, `vk pr`, `vk issue`, and
`vk resolve` all use this helper for consistent transcript and fallback
behaviour. With App authentication, all three commands use `AppCommand`. The
App resolver uses `AppGraphql`, which records only the operation and HTTP
status.

The `vk resolve` flow keeps its options in a `ResolveOptions` value defined in
`src/resolve/mod.rs`. `transcript` is always present; `message`, `timeout`, and
`connect_timeout` exist only in builds with the `unstable-rest-resolve` feature.
`run_resolve` in `src/commands/resolve.rs` builds the options for either path.
The personal branch passes them to `GitHubResolution::connect`. The App branch
constructs `AppResolution::new(&client)` around the App GraphQL client, passes
the no-message options to `resolve_comment`, and so never reaches the REST
reply path. Both branches call `resolve_comment(&api, reference, &options)` and
share the `resolve_failure` wording in `src/commands/resolve.rs`. The
transcript test helpers in `tests/support/transcript.rs` provide
`isolated_vk_command`, which clears the child environment and confines
configuration discovery to a sandbox, plus transcript readers and operation
assertions. `tests/resolve_transcript.rs` and `tests/resolve/transcript.rs`
include them.

### Trusted API origins

`src/api_origin.rs` owns the trusted destination policy shared by reply host
configuration and the shared GitHub App API adapter in `src/github_app/api.rs`.
`ApiOrigin::parse` accepts `https://api.github.com` or HTTP on a loopback IP
address for tests and stores the normalized origin. Both adapters validate the
origin before attaching credentials. New credential-bearing callers must reuse
this policy. Its `authority` supplies the quota key, `url` builds request
destinations, and `into_string` transfers the validated origin to the reply
adapter.

### Filesystem access

Whitaker's capability-filesystem policy rejects `std::fs`, so production code
reaches files through `src/fs_access.rs` (`create_file`, `read_to_string`,
`open_file`, `read_private_file`, and `open_owned_dir`). The `open_file` helper
opens through the parent capability and rejects non-regular files. On Unix it
uses non-blocking and no-controlling-terminal flags. The reply body reader in
`src/reply/entry.rs` and the `FETCH_HEAD` reader in
`src/reply/entry/discovery.rs` use `open_file`. The host configuration and
token reader uses `read_private_file`. Other permitted callers are the GraphQL
client's transcript writer, the `FETCH_HEAD` reader in `ref_parser/git.rs`, the
shared key loader in `github_app/auth/local_key.rs`, and the quota ledger in
`github_app/budget/store.rs`, which creates and opens its state directory with
`open_owned_dir`. On Unix, `read_private_file` checks the permission bits on
the open handle and refuses a file that group or other users can reach, so the
file read is the file checked; platforms without Unix permission bits skip that
check. `read_private_file` reads into a preallocated zeroizing byte buffer
bounded to 64 KiB plus one growth byte, validates UTF-8, and hands the same
allocation to a zeroizing string, so intermediate secret copies are cleared on
every exit path. `create_file`, `read_to_string`, and `read_private_file` open
the path's parent as a `cap_std::fs::Dir` and act on the file name beneath it,
while `open_owned_dir` creates the supplied directory (if needed) and opens
that directory itself rather than a parent. `fs_access` is the main production
caller of `ambient_authority`, because the transcript path comes from the
command line and Git reports where `FETCH_HEAD` lives; it does not confine a
path to a preselected root. One watch read bypasses it: `LedgerStore::peek` in
`src/github_app/budget/store.rs` opens the state directory with
`Dir::open_ambient_dir(path, ambient_authority())` directly, so a reader
without the lock sees one complete ledger, and that read does not pass through
`fs_access`. Integration tests call `ambient_authority` through
`tests/support/capfs.rs`, whose helper returns `io::Result` instead of
panicking, and also directly in the quota tests that build a sandbox directory
(`tests/watch_bdd/quota.rs` and `tests/watch_observe/quota.rs`). `cap-std` is a
regular dependency (it was already a dev-dependency).

`cap-std` resolves symlinks within the opened directory and refuses one whose
target escapes it, including an absolute target, which `std::fs` would follow.
A transcript path or `FETCH_HEAD` that is itself such a symlink therefore
fails, and the callers handle that like any other I/O error. The restriction is
intentional, and a test records it.

### Shared GitHub App module

[src/github_app/](../src/github_app/) owns the GitHub App identity shared by
`watch`, `pr`, `issue`, and `resolve`: the trusted `watch-host.toml` loader,
the private-key token provider, the metered HTTP and API adapters, the
permission types and per-command scopes, and the host-local request ledger. It
does not depend on watch diagnostics or stream policy;
`src/watch/diagnostic.rs` maps its errors into watch diagnostics.
[ADR 0012](adrs/adr-0012-shared-app-authentication-for-commands.md) records the
boundary and identity-selection rules.

Table: Ownership within `src/github_app/`.

| Module                | Owns                                                                                          |
| --------------------- | --------------------------------------------------------------------------------------------- |
| `host_config`         | The trusted `watch-host.toml`. The only source of App identity, key path, and origin.         |
| `auth`                | The `TokenProvider` port, token scopes, and the in-process key adapter.                       |
| `permissions`         | Permission access levels, read-only watch scopes, and per-command scopes.                     |
| `http`, `api`         | The `HttpPort` every metered request crosses, origin validation, counting, and GraphQL.       |
| `budget`              | The `Budget` port, the pure admission model, and the ledger file processes share.             |
| `clock`               | The injected `Clock` port and its system and fake implementations.                            |
| `graphql`             | App-authenticated GraphQL executor: owns the credential, retries reads, sends mutations once. |
| `graphql_diagnostics` | Sanitized App request failures that classify responses without quoting them.                  |
| `telemetry`           | Request and budget metrics shared by every App-authenticated command.                         |

`src/commands/auth.rs` selects between the App and the existing personal-token
path. An explicit non-empty `--github-token` selects personal authentication
before host-file loading. Otherwise, a configured host selects the App. With no
`VK_WATCH_HOST_CONFIG` override, an absent default file keeps the previous
personal behaviour. Without the CLI token override, a missing or invalid
explicit host path is reported, and App failures never fall back. The App
adapter keeps the installation token inside the metered client and never routes
it through the personal client's environment-selected endpoint or the REST
reply helper.

The shared `github_app::host_config` loader uses an explicit non-empty
`VK_WATCH_HOST_CONFIG` first. Otherwise it considers only absolute values for
`XDG_CONFIG_HOME` and then `HOME`. Open a regular file once, check that handle
for group or other write access on Unix, and read at most 64 KiB of UTF-8 TOML.
Reject `extends` before deserializing the host settings. Keep this
credential-bearing configuration separate from project discovery.

### Watch observer

`vk watch` lives under [src/watch/](../src/watch/) and is deliberately separate
from the rest of the program: it authenticates only as a GitHub App
installation through `src/github_app/`, owns its observation policy and output
contract, and never reads a personal token. Its design is
[VK watch design](vk-watch-design.md).

Table: Ownership within `src/watch/`.

| Module                       | Owns                                                                                       |
| ---------------------------- | ------------------------------------------------------------------------------------------ |
| `early_mode`, `entry`        | Framing decided from `argv` before parsing; the composition root for production adapters.  |
| `plan`, `target`, `duration` | Validation of the invocation. Pure.                                                        |
| `stream`                     | The GitHub Event Streams adapter: frame parser, subscription client, and listener.         |
| `policy`                     | Required checks: reads rulesets and branch protection, and selects the evidence for them.  |
| `snapshot`                   | The GraphQL read of a pull request, the REST read of a run, and check classification.      |
| `verdict`, `reducer`         | The verdict table and the observation state machine. Pure; no I/O, clock, or randomness.   |
| `observe`, `session`         | The driver that performs the reducer's effects, and one whole session over injected ports. |
| `outcome`, `diagnostic`      | Exit classes and the mapping from stops to diagnostics.                                    |
| `output`, `telemetry`        | Result documents, diagnostics, the human transcript, and watch-specific metrics.           |

Rules that hold across watch and the shared App modules it uses:

- The reducer decides; adapters do. A change to when a verdict is published
  belongs in `reducer` and must keep
  `verdicts_rest_only_on_verified_complete_evidence` passing. That property is
  checked for non-vacuity by `generated_sequences_reach_every_material_class`.
- A credential is attached only to a URL that
  `github_app::api::ApiClient` builds from the validated origin. A URL taken
  from a response is never authenticated.
- `github_app::api::Secret` has a redacting `Debug`. Keys, JWTs, and tokens must
  not reach logs, diagnostics, or snapshots. The App process tests derive the
  JWTs recorded by the stub and assert those and the installation token are
  absent from output and transcripts. `github_app::graphql_diagnostics`
  classifies App failures by status and GraphQL error class without retaining
  response text, and App transcripts record only the operation and status.
  `AppGraphql` retries transient read failures within a fixed attempt bound and
  fresh ledger admission per attempt; mutations are single-attempt and report a
  lost, undecodable, or null-payload response as
  `VkError::AppMutationUncertain`. Repository owner and name segments pass
  `repo_segment::is_valid_segment` before URL construction. An explicitly
  supplied default repository that fails validation returns `InvalidRef`
  instead of falling back to `FETCH_HEAD` or `origin`.
- Time comes from `github_app::clock::Clock`. Tests use
  `github_app::clock::fake::FakeClock`, which advances only when something
  sleeps on it, so no watch unit test waits.
- Unknown values from GitHub become `CheckState::Unknown`, which can never
  contribute to a passing verdict. The GraphQL response is decoded into the
  hand-written shapes in `snapshot/wire.rs` for that reason; the
  `graphql_client` derive there validates the query against the vendored schema
  and supplies its variables.
- Every snapshot reader takes its token from `snapshot::Tokens`, which the
  session builds, and passes each reply through `snapshot::response::usable`
  before decoding it. A new reader uses both instead of repeating renewal or
  status classification. `github_app::auth::TokenScope` names the repository
  and the read permissions a target needs, and a target asks for nothing more.
  `Tokens` renews five minutes before expiry plus up to a minute of jitter
  drawn once for each invocation. Anything that keeps a connection open asks
  `renewal_due_in` when it opens the connection and keeps that deadline,
  because another reader may renew the shared token first.
- `github_app::budget::headers::is_rate_limited` is the one test for a rate
  limit. GitHub names some limits only in the body, in a 403 message or a
  GraphQL error of an answer with status 200, so it reads both, and
  `ApiClient::send` settles the resulting pause with the ledger before any
  caller decodes the reply. `AppGraphql` applies the same test before mapping a
  non-success status, so a rate-limited 403 is reported as `RateLimited`, not
  `PermissionDenied`.
- Every request is admitted by `github_app::budget::Budget` inside
  `github_app::api::ApiClient` (in `send`, or `open_stream` for the event
  stream) and settled there with the response's rate headers; nothing else
  reserves or settles, and no code sends through `HttpPort` or `StreamPort`
  directly. A `Secret` knows whose allowance it draws on, so a new call site
  cannot charge the wrong one. `github_app::budget::model` is pure and owns the
  rules (`INV-budget`); `github_app::budget::store` owns the lock and the file;
  `FileBudget` only joins them. A request that is not admitted surfaces as
  `ApiError::Deferred`, and the reducer waits it out as `Blocking::Deferred`.
  Tests use `github_app::budget::fake`.
- `github_app::telemetry` owns the request and budget metrics shared by every
  App-authenticated command; the metric names retain their historical
  `vk.watch.*` prefix for compatibility. `watch::telemetry` owns the
  watch-specific stream, fallback, and token-renewal metrics. Labels are fixed
  classes, never paths, tokens, or raw errors. A `RequestRecord` records each
  request or stream opening once, as `cancelled` if it is dropped. Neither the
  library nor the commands install a recorder, so metrics are collected only
  where an embedder installs one; the clock is still read and a `debug` event
  is emitted for each, shown with `RUST_LOG=vk::github_app::telemetry=debug`.
  Tests capture counters and histogram samples with `telemetry::recorded`.
- An event is a reason to read and nothing else. `stream::Listener` sends the
  driver only `StreamSignal`s (attached, detached, unavailable, hint) and never
  parses a payload; `reducer/stream.rs` owns what they mean, including
  `INV-dirty`: a read overtaken by a hint or a change of stream status never
  decides and is repeated. `an_overtaken_read_never_decides` checks it, and
  `generated_sequences_overtake_verifications_and_reach_verdicts` checks that
  the property is not vacuous. The Event Streams protocol is a preview: keep
  every fact about it inside `stream`.
- Ports added for the stream, each with one production implementation and one
  fake, and no other permitted use: `github_app::http::StreamPort` and
  `github_app::http::Chunks` (a response body read as it arrives; reached only
  through `ApiClient::open_stream`, so a stream request is admitted and counted
  like any other), `observe::Hints` (what the driver listens to beside its read;
  `NoHints` when polling), and `github_app::budget::StreamCapability` (the
  one-hour "not enrolled" finding, kept in the ledger file by `FileBudget`).
  `stream::beside` runs the listener in the session's task and drops it when
  the observation ends; it is not a general task spawner.
- A subscription identifier is validated by `SubscriptionId` before it is
  placed in a path, and the stream address is built from it. `events_url` in a
  reply is never used.
- `--required` changes what a snapshot holds, not how a verdict is reached.
  `policy::RequiredSnapshots` wraps the pull request's snapshot source and
  replaces each snapshot's checks with `policy::select` of them: the records a
  requirement asks for, plus one pending `expected` record for each requirement
  nothing answers. The reducer and `verdict::evaluate` are unchanged.
  `policy::read` establishes the requirements from rulesets and from classic
  branch protection; a refusal of either is `FetchFailure::Requirements`, never
  an empty policy, and only the two exact messages in `NOT_REQUIRED` let a
  `404` mean "nothing required". The wrapper reads the policy again whenever a
  snapshot could decide, when the base changes, and after five minutes, so no
  verdict rests on a remembered policy. The wrapper is for pull request targets
  only and is composed in `session`. `snapshot::answered` is the shared first
  step of classifying a reply, for callers that read a refusal differently from
  `snapshot::response::usable`.
- A name taken from a reply is checked before it is placed in a request path:
  `policy::read::branch_path` refuses dot and empty segments and
  percent-encodes the rest.
- Options whose capability is not implemented are refused in
  `entry::refuse_unavailable_capabilities` before any credential is used.

A request's `family` is `rest`, `graphql`, or `stream`, and its `outcome` is
`response`, `stream`, `timeout`, `transport`, `body_too_large`, or `cancelled`.

| Metric                                 | Labels                                                                          |
| -------------------------------------- | ------------------------------------------------------------------------------- |
| `vk.watch.requests.total`              | `family`, `outcome`, `status_class`                                             |
| `vk.watch.request.duration.seconds`    | `family`, `outcome`, `status_class`                                             |
| `vk.watch.requests.deferred.total`     | `reason`                                                                        |
| `vk.watch.requests.rate_limited.total` | `family`                                                                        |
| `vk.watch.budget.busy_waits.total`     | none                                                                            |
| `vk.watch.budget.cooldowns.total`      | `outcome` (`recorded`, `ledger_unavailable`)                                    |
| `vk.watch.stream.signals.total`        | `signal`, `reason`                                                              |
| `vk.watch.stream.fallbacks.total`      | `reason`                                                                        |
| `vk.watch.token.renewals.total`        | `outcome` (`renewed`, `transient`, `denied`, `signing`, `protocol`, `deferred`) |

_Table 1: Watch metrics and their labels._

Process-test roots select the stub extension modules they use from
`tests/support/watch/stub_github_*.rs`. App response scripting, check pages,
run pages, and watch controls compile only in their consuming test binaries.
`watch_assertions.rs` similarly owns watch-only JSON assertion helpers. The
shared stub owns server state and request handling. Extensions are private test
adapters and expose no production interface. This keeps dead-code validation
active without module-wide lint expectations.

Process tests run the real binary against `tests/support/watch/stub_github.rs`,
a loopback stand-in for the requests a watch makes. Unscripted, it answers as
an account outside the Event Streams preview does; `stream_events` enrols it
and scripts when the first stream sends an event or hangs up, counted in checks
reads so that no test sleeps. A listening watch polls only every few minutes,
so stream tests set a deadline far shorter than that. Its base branch requires
nothing until `with_policy` gives it a ruleset or branch protection, or
withholds the permission to read them. The sandbox in
`tests/support/watch/mod.rs` clears the environment and uses a temporary home,
so a developer's token or host configuration cannot leak into a test. The key
pair under `tests/fixtures/watch/` is a throwaway generated for these tests; it
authenticates nothing and must never be replaced by a real key. Git does not
preserve owner-only permissions, so tests copy the private half to a temporary
file with mode `0600` before loading it.

### Agent context

`src/agent_context.rs` assembles the document `vk context` writes. Inputs come
from the built `clap` command, and behaviour, renderer, and output claims from
the `OrthoConfigDocs` metadata of each argument struct, carried into
`ortho_config::agent_context` types through their shared serialized form.
`declarations()` pairs each command with its metadata, its examples, and the
defaults it applies to options the grammar leaves absent until configuration is
merged. `the_defaults_described_for_watch_are_the_ones_it_applies` fails when a
declared default is not the one the command uses.

- A new subcommand needs an entry in `declarations()`; without one the context
  cannot be assembled and `every_command_is_declared` fails.
- Declare a claim on the argument struct with `#[ortho_config(...)]`, never in
  the adapter, and only when a test shows the command honours it. A command
  that declares no output gets none.
- Add an exit class to `WatchArgs` when adding a `DiagnosticClass`; a test
  compares the two.
- The module is an interim adapter owned by `main`: nothing else may call it.
  Replace it when an OrthoConfig release generates the document, including
  positional operands, from the derive alone.

### Resolve tracing

Only the resolve coordinator uses `in_resolve_span`. It instruments the entire
operation so lookup, reply and resolution inherit the comment span while the
future is polled. Holding a span guard across an await would also attribute
unrelated work on the same executor thread to that comment.

### REST resolve client

REST review-comment replies use octocrab through its raw `_post` route. The
`http` and `octocrab` entries in `Cargo.toml` are direct dependencies: `http`
supplies the header types, while octocrab owns authentication, base-URI
handling, and request execution. The octocrab `retry` feature remains excluded
so the reply path stays retry-free.

The connection timeout maps to octocrab's connect timeout. `post_reply` applies
one total deadline to the complete `_post` operation, including connection,
write, and response handling. Separate read and write timeouts would compete
with that deadline. Each nonblank attempt is classified once. The client
records that outcome before mapping it to the command result. Blank messages
cause no request and record no attempt.

Status interpretation remains in `vk`: the resolve client warns and continues
for HTTP 404, accepts other successful statuses, and maps every other non-2xx
status to `VkError::RequestContext` with the route and status.

`post_reply` returns `ReplyOutcome::Posted` only when the server acknowledges
the reply with a successful status. An empty or whitespace-only body skips the
request, and it and a 404 are `ReplyOutcome::NotPosted`, so resolution
continues without claiming that a reply was posted.

`resolve_thread` returns `BadResponse("missing resolveReviewThread")` when the
mutation payload is null on the personal path, so a null answer never counts as
resolved. The App adapter overrides the executor's mutation report and returns
`VkError::AppMutationUncertain` with thread-check guidance instead.
`get_thread_id` treats a page with absent nodes as empty, keeps following the
cursor, and returns `CommentNotFound` only after the last page.

`resolve_comment` in `src/resolve/flow.rs` owns the order of one resolution and
takes the same `(api, reference, &ResolveOptions)` arguments in every build. It
reaches GitHub only through the `ResolutionApi` port: it looks up the thread,
posts an optional non-blank reply when the `unstable-rest-resolve` feature is
enabled, then resolves the thread. `GitHubResolution` in
`src/resolve/github.rs` is the personal adapter; `run_resolve` builds it, and
with it the GraphQL client and its optional transcript writer. The adapter
builds the REST client only when a reply is sent. `AppResolution` in
`src/resolve/app.rs` is the App adapter over the shared `GraphqlExecutor` and
refuses a reply before sending any request. When resolution fails after an
acknowledged reply, `resolve_comment` returns
`ResolveError::ReplyPostedResolutionUnconfirmed`, which carries no command-line
wording; `src/commands/resolve.rs` words it, advising a check of the thread
before retrying without `--message`. The order and the partial outcome are
tested with a fake port in `src/resolve/flow/tests.rs`. Without the feature,
supplying `--message` on the personal path returns `VkError::ReplyUnavailable`
with exit code 2 before any request. Under the App, any supplied message is
refused with `VkError::AppReplyUnsupported` before any credential or request in
every build.

The REST reply boundary emits bounded metrics through the `metrics` crate. The
`vk.resolve.rest_reply.requests.total` counter and
`vk.resolve.rest_reply.duration.seconds` histogram use the fixed `outcome`,
`status_class`, and `failure_category` labels. `outcome` is one of `success`,
`not_found`, or `failure`; `status_class` is one of `1xx`, `2xx`, `3xx`, `4xx`,
`5xx`, `other`, or `none`; and `failure_category` is one of `none`,
`http_status`, `timeout`, or `transport`. The
`vk.resolve.rest_reply.timeouts.total` counter has no labels. These signals
measure attempts, elapsed time, and total-deadline expirations without adding
repository, comment, route, or raw-error values to metric cardinality. The
module records metrics through the configured recorder and does not install a
global recorder itself.

### Integration test helpers

Each integration binary includes only the helpers it calls. The shared
`tests/utils/mod.rs` owns the loopback listener and shutdown handle. Include
`capture.rs` beside it to inspect request bodies, `sequential.rs` to script
plain responses, and `command.rs` to configure the executable. Request payload
assertions specific to the end-to-end suite live in `tests/e2e/`. Each binary
sets `cfg(test)`, so that flag cannot select individual consumers.

### GraphQL transport

`src/api/client/transport.rs` owns the pooled Hyper/rustls client used by the
bespoke GraphQL client. It supports HTTPS for production endpoints and plain
HTTP only for loopback stub servers used by tests. `GraphQLClient` owns request
transcripts, non-2xx classification, and the `backon` retry loop; the transport
only executes one HTTP attempt and maps failures to `VkError::RequestContext`.

Each attempt has one total deadline covering request submission and response
collection. Cancelling that deadline drops the in-flight request or body-read
future. Response collection is capped at one MiB before bytes are accumulated,
so chunked and content-length responses cannot make the client retain an
unbounded body.

The transport's private context and collection helpers are only composed by one
transport attempt. Do not call them from `GraphQLClient`: it retains ownership
of retry, transcript, and HTTP-status policy.

The private GraphQL metrics module records one counter and duration histogram
per attempt. Its fixed labels are `outcome` (`success` or `failure`),
`status_class` (`1xx`, `2xx`, `3xx`, `4xx`, `5xx`, `other`, or `none`), and
`failure_category` (`none`, `http_status`, `timeout`, `transport`, `body_read`,
or `body_limit`). Never add tokens, payloads, endpoint URLs, operation names,
repository names, identifiers, response bodies, or raw errors as labels. The
transport's tracing span uses the same bounded classifications and no sensitive
fields.

### Typed GraphQL operations

Each GraphQL operation is a named document under [`graphql/`](../graphql/). The
`wire` submodule of the consumer feature derives `graphql_client::GraphQLQuery`
with the vendored `graphql/schema.docs.graphql` schema and its operation
document. Code generation checks the selection and variables against that
schema at compile time and produces the operation's variables and response
types.

Keep the derive and everything downstream of it in that private submodule, not
in the consumer module itself: the operation marker, generated-variable
construction, response envelopes, and the `GraphQLClient` call all belong
there. The submodule's job is to flatten each response into the domain shapes
the parent module already defines, so that no generated type and no wire
envelope escapes the boundary. `src/issues/` and
[`src/branch_pr/`](../src/branch_pr/) are the worked examples.

The generated types remain private to that submodule. `GraphQLClient` exposes
`run_operation` for operations whose generated response type matches the
required data. Consumers that need the established hand-written domain shape
use the internal `run_operation_as` boundary: codegen still builds and checks
the query, while `serde_path_to_error` deserializes the response into the
chosen target. This preserves documented leniency, such as missing `isOutdated`
fields being treated as current and review states retaining their wire value.

Paginated operations implement the internal `CursorVariables` trait for their
generated variables and use `paginate_operation_as`. The helper clones the base
variables, replaces the cursor for each request, stops at the first page
without a next cursor, and discards accumulated items if a request or mapping
fails. It caps a traversal at 1,000 pages. The crate-visible `CursorHistory` is
the single owner of cursor cycle detection: typed GraphQL paginators seed it
with the request's initial cursor and record each returned cursor before a
follow-up request. Only typed GraphQL paginators may use this history.

A traversal that a test needs to drive page by page is generic over a narrow
fetcher trait defined in the same `wire` submodule. The trait's method takes
domain-shaped request parameters and returns a domain-shaped page; the
`GraphQLClient` implementation is the only production one, and `automock`
supplies the test double. Never put generated variables or response types in
that trait's signature, or the mock would reintroduce exactly the coupling the
submodule exists to remove. `src/branch_pr/wire.rs`'s `PrForBranchFetcher` is
the worked example.

Hand-written wire envelopes that model GraphQL connection `nodes` use the
internal `api::deserialize::nullable_nodes` deserializer. It is limited to
connection nodes: an absent or null list becomes empty and null entries are
discarded, matching the established domain representation. Do not apply it to
fields where null has a distinct business meaning.

GitHub custom scalars are mapped in
[`src/api/scalars.rs`](../src/api/scalars.rs) with aliases named after the
schema scalars. The current operations use `DateTime`, `URI`, and `BigInt`; add
a shared alias there when a new operation needs another scalar so the derive
fails clearly until its mapping exists.

The schema is vendored so builds do not depend on a live GitHub schema. Refresh
it with the commands in [`graphql/README.md`](../graphql/README.md), then run
the relevant formatting, lint, and test gates. Do not edit the generated schema
by hand; record the refresh date and reason in the commit message and repair
any query that no longer validates before committing.

## Coverage: what each lane owns

Main owns every persistent coverage output. `coverage-main.yml` answers a push
to `main`, generates ratcheted coverage and uploads it to CodeScene.
`coverage.yml` answers a pull request, generates coverage for its own ratchet
check, and contacts CodeScene not at all. The decision and its alternatives are
recorded in [ADR 002](adrs/adr-0002-main-owns-coverage-publication.md).

`coverage-main.yml` also carries `lint-warmup`, which runs the lint lane's
compiling targets on Ubicloud so a pull request's first lint reads a warm
compiler cache.

`make test-workflow-contracts` holds the coverage split by running
`cv005-contracts check`, the shared contract library in `leynos/shared-actions`
(`packages/cv005-contracts`), from a full commit named by `CV005_CONTRACTS_REF`
in the Makefile; CI runs it in a "Check the CV-005 contracts" step. A fix to
the rules is therefore a pin bump. The target needs `uv`, which fetches the
Python 3.13 the library runs under. The repository's only parameter is
`repository` in `.github/cv005.toml`. The library's own suite proves each rule
refuses the shape it exists to refuse, so this repository keeps no copy of the
readers or the refusal cases.

What the library holds: no workflow a pull request can reach, directly or
through local reusable workflows, names CodeScene, its token or its uploader;
the push-to-`main` publisher is the one place that uploads, behind a check step
whose sole command reports whether the token is set and an upload condition
that also requires `github.ref == 'refs/heads/main'`; the token reaches the
upload only as its `access-token` input, never through an `env`; the
publisher's checkouts set `persist-credentials: false` and its permissions are
`contents: read`; the concurrency group is keyed on the ref and never cancels;
and the coverage steps of the pull-request lane and the publisher measure one
selection at one commit of the shared actions, the lane publishing no artefact.
The retired `installer-checksum` input, the `CODESCENE_CLI_SHA256` variable and
the `get-codescene-sha` dispatch stay retired for the same reason. Workflows
are read strictly, so a duplicate key, or a workflow declaring both a quoted
and an unquoted `on` key, is refused rather than silently resolved, and a
reading failure exits 2 rather than passing.

The contracts that remain in `tests/workflow_contracts.rs` are the ones about
where each lane runs and what it may bill, how Markdown is linted, and which
runs a newer push cancels. They derive what they assert from each workflow's
own triggers and calls rather than from a list of file names, so adding a
workflow asks the question again instead of slipping past a contract keyed on
names. One binary rather than one per contract means the reader is compiled
once, and every item in it is used by the binary that compiles it, so no
`dead_code` allowance is needed.

A pull request runs each test once. The coverage step in `coverage.yml` runs
the suite. The `unstable-rest-resolve` job lints the feature
(`make lint-clippy`) and runs `make test-unstable-rest-resolve`, whose recipe
runs only the tests that exist with the feature: the `resolve` integration
test, which is compiled out without it, and the `resolve::flow` and
`resolve::rest` unit tests. It once ran `make test`, which repeated every
default-feature test beside the coverage step. `--list` under each feature set
shows the difference is exactly those tests, apart from the few in
`resolve::flow` that run under both, so a new feature-gated test outside
`tests/resolve.rs`, `resolve::flow` and `resolve::rest` must be added to the
recipe. `tests/workflow_contracts/suite_once.rs` reads each pull-request step
by the command it runs, through `suite_shell.rs`, which splits a command the
way the shell does, and holds the split: no step runs the suite, the coverage
step runs unconditionally, the feature job runs its target and lints the
feature, and the target's recipe enables the feature and is not widened with
`--all-targets`, `--all-features` or `--workspace`.

### Reading the workflows

The reader parses with `serde_norway`, the maintained fork of `serde_yaml` that
the estate's other Rust workflow contracts use. It reads YAML 1.2 and refuses a
mapping that repeats a key, where PyYAML keeps the last value in silence; a
workflow declaring `runs-on` twice would otherwise be read with one label
discarded.

Reading is fallible and says so: `load` returns a `WorkflowError` for a
directory it cannot list, a file it cannot read or parse, YAML that is not a
mapping, or a directory holding no workflows at all, since every contract over
an empty set passes. Nothing is discarded, because a contract that silently
inspects four workflows where there are five reports success for the one it
never saw. The extension test is case-insensitive, since GitHub reads `.YML` as
readily as `.yml`.

`load` takes a `cap_std::fs_utf8::Dir` capability rather than a path. The
fixture opens it once with ambient authority, at the boundary, and nothing
below it takes ambient authority again; the reader's own tests hand it a
temporary directory instead.

Parsing covers all three scopes from which GitHub exports an environment:
workflow, job, and step. A reader seeing only two would call a workflow clean
while its widest scope held the secret. Triggers are read as a scalar, a
sequence, or a mapping, under the `on` key and under the boolean `true` it
becomes in a YAML 1.1 tool, because `on: [push, pull_request]` read as a
mapping would be one event with a strange name.

Every rule is also tested against constructed workflows that break it one way
at a time, and the classifier and condition splitter carry `proptest`
properties over generated, workflow-shaped input. Run against the repository
alone, a rule is only ever seen passing, which is also what a rule that checks
nothing does.

### Markdown is linted through the pinned action alone

`markdown_is_linted_only_through_the_pinned_action` checks both directions: the
action is pinned to the commit `21c1be1b93ad9ed58fa840aacc3f279cde2a72ff`, and
no step invokes the linter from a shell. The commit matters because the
previous pin, `4580e161`, is the _annotated tag object_ for v24.2.0. A tag
object's SHA is immutable, so the old pin was not unsafe, but it is not a
commit, and the estate's rule asks for the commit the tag points at. The shell
direction matters because a `run:` invocation takes whatever linter version the
runner image carries, which is not a pin at all.

## CI lanes: where each one runs and what it may bill

This repository's pull-request, push and tag lanes run on Ubicloud
(`ubicloud-standard-2`) and are billed per minute. Its manual and automation
lanes stay on GitHub-hosted runners, where minutes are free for a public
repository. The coverage upload on `main` is the exception among push lanes: it
blocks no one's work, so it runs on a GitHub-hosted runner.
`tests/workflow_contracts/placement.rs` holds the rules, deriving what it
asserts from each workflow's own triggers rather than from a list of job names,
so adding a lane asks the placement question again instead of slipping past a
contract keyed on names. It is a module of the same
`tests/workflow_contracts.rs` binary as the other workflow contracts and reads
the workflows through the same fallible reader; the actionlint registry is read
through a capability for `.github` opened in its own fixture.

### The fork fallback

A pull request from a fork cannot obtain a paid runner, so a pull-request lane
naming one outright would leave every fork contributor's pull request with no
runner at all. Setting the repository variable `UBICLOUD_RUNNERS` to `off`
sends each lane that names Ubicloud to a hosted runner as well; the `build` and
`release` jobs in `release.yml` then run on `ubuntu-24.04`, which keeps the
release binaries' glibc floor. A pull request Dependabot opened takes the
hosted arm too: hosted minutes cost nothing on a public repository, and
Dependabot opens many pull requests, which therefore build cold. The guard
tests the pull request's author, not `github.actor`, because the actor is
whoever triggered the run, so a person pushing to a Dependabot branch would
flip the runner. The `build-test` lane in `coverage.yml` therefore chooses:

```yaml
    runs-on: >-
      ${{ (github.event.pull_request.head.repo.fork
      || github.event.pull_request.user.login == 'dependabot[bot]'
      || vars.UBICLOUD_RUNNERS == 'off')
      && 'ubuntu-latest' || 'ubicloud-standard-2' }}
```

The `unstable-rest-resolve` lane names `ubuntu-latest` outright. It has no
cache step, so it needs nothing only Ubicloud provides, and a lane that can
reach no paid runner leaves a fork nothing to fall back from. It stays a
required check under the same name.

The continuation sits at the same indent as the first line of the scalar. A
continuation indented one level deeper keeps its line break, and GitHub
evaluates the broken value regardless, so a green run is not evidence that the
expression is well-formed. `no_runner_selection_carries_an_embedded_line_break`
reads every `runs-on` from the parsed document and refuses one containing a
break, which is the only way to tell the two apart.

`every_pull_request_lane_falls_back_for_a_fork` checks three separate things:
that the lane chooses rather than naming a label outright, that it chooses on
the fork field or the Dependabot author rather than on some other field that
happens to read similarly (`github.actor` included), and that the two arms are
exactly the hosted label and the paid one. Reading the arms rather than
matching the whole expression against a pattern means a lane that is correctly
placed but merely wrapped differently still passes.

### Ceilings

Every paid lane declares `timeout-minutes`. Without one a job inherits GitHub's
six-hour default, which costs nothing on a hosted runner and is the expensive
failure mode on a per-minute one.

The values are sized from measured work rather than chosen. Taken on 2026-09-17
from the last three green pull-request runs and the last green push run:

| Job               | Queue (s) | Run (s)       |
| ----------------- | --------- | ------------- |
| `build-test`      | 2         | 237, 302, 420 |
| `coverage-upload` | 3         | 184           |

_Table 2: Measured queue and run times per job before the move._

Two things follow. There is no queueing to relieve here, so the case for the
move is consistency and the fork-fallback shape rather than contention. And the
ceilings are sized against those figures doubled, because these lanes move from
four vCPUs to two: a ceiling sized from the hosted figure would cancel an
ordinary run rather than a hung one.
`every_paid_lane_declares_a_bounded_ceiling` holds each lane inside a measured
band, and refuses a paid lane it has no measurement for at all.

### Every form `runs-on` can take

GitHub accepts `runs-on` as a scalar, as a sequence of labels, or as a `group`/
`labels` mapping. The reader modelled only the scalar and treated everything
else as a job that declares no runner, which meant the other two forms were
invisible to every contract here rather than merely unhandled. A lane written
`runs-on: [self-hosted, ubicloud-standard-8]` names a runner, can name a paid
or unregistered one, and was skipped in silence by the placement, ceiling and
registry contracts alike.

All three forms are now modelled, and a shape GitHub does not accept is refused
loudly rather than read as an absent runner. `Delegated` now means one thing
only: the key is not there, because the job calls a reusable workflow.

### Rules tested one break at a time, and properties

`tests/workflow_contracts/placement_tests.rs` breaks each placement rule one
way at a time against constructed workflows: a bare paid label on a
pull-request lane, a fallback on the wrong field or with the wrong arm, a paid
lane with no ceiling or no measured bounds, and a `runs-on` of no accepted
shape.

The readings that take input a maintainer writes by hand are stated as
`proptest` properties. `arms_of` is driven over arbitrary arm counts, orders
and surrounding whitespace, and over a malformed expression whose final quote
is missing: a reader inventing an arm from the dangling run would let a
mistyped fallback satisfy the fork-fallback contract. The labels in use are
compared with a reference model over generated jobs written in every `runs-on`
form, group-only mappings and delegating jobs included. And each measured
ceiling is checked to pass exactly within its band. Trigger shapes are covered
by the shared reader's own cases and properties.

### The actionlint registry

actionlint rejects a `runs-on` label it does not know, so `ubicloud-standard-2`
is registered in `.github/actionlint.yaml`. The contract holds the registry and
the labels in use **equal in both directions**.

The second direction is the substantive one. A subset assertion catches an
unregistered label, which actionlint would have caught anyway, but it says
nothing about a registration left behind after its lane moved away, and that
stale entry is what lets a second paid provider's label appear in a workflow
without anyone deciding to pay for it. The labels in use are derived from both
arms of a conditional and from every job, minus a frozen set of GitHub-hosted
labels. The set is frozen rather than derived from a prefix, because a prefix
test would let a second provider's labels pass as hosted and so escape the
registry question entirely, which is the defect being guarded against.

Jobs that call a reusable workflow are exempt: they declare no `runs-on`, and
the label is the called workflow's business rather than this repository's.

### What stays hosted

`delayed-pr-comment.yml` answers only `workflow_dispatch`, and
`dependabot-automerge.yml` answers `pull_request_target` and
`workflow_dispatch`. Neither is a pull-request nor a push lane, so
`api_bound_lanes_stay_on_hosted_runners` requires them to stay where minutes
are free.

### Superseded pull-request runs are cancelled

A second push to a pull request leaves the run already in flight charging a
full set of minutes for a result nobody reads. `coverage.yml` therefore
declares a workflow-level concurrency group keyed on the pull request, and
`cancel-in-progress: ${{ github.event_name == 'pull_request' }}`.

The guard is on the event rather than a literal `true`, so a push or dispatch
trigger added later cannot start cancelling the runs that write the record.
`pull_request_target` is out of scope: `dependabot-automerge.yml` runs on it
and merges, so cancelling it mid-write is not a saving. The push-to-`main`
publisher queues instead, as described under the coverage lanes above.

### Job names

`no_required_context_interpolates_its_runner` refuses an expression in
whichever of the two a required context is derived from: a job's `name` when it
declares one, and its identifier otherwise. Either one carrying the runner
label changes the context when the label does, and the ruleset then requires a
context that nothing reports.

## Fetching dependencies before tests

Some tests start their own `cargo`. Cargo resolves dependencies while it holds
the package-cache lock in `$CARGO_HOME`, so a nested `cargo` that resolves cold
can wait on another build for many minutes, or reach the network in the middle
of a test. `make test` therefore runs `cargo fetch --locked` first, for the
effective test target (`CARGO_BUILD_TARGET` when set, otherwise the host), and
a failed fetch stops the run before any test starts. Nested cargo calls in
tests then run offline. Prepare a direct `cargo test` or `cargo nextest` run
with the same fetch first. The estate lint rule `nested-cargo-offline-tests`
checks both halves. No Cargo configuration file here sets `build.target`; if
one ever does, the fetch must name that target too.

`make test` also pays for the `trybuild` build before the timed run. It builds
the test binaries with the flags of the run (`--no-run`) and runs
`graphql_codegen_ui` once, because `--no-run` leaves `trybuild`'s own build tree
(`target/tests/trybuild`) empty. On a cold target the warm-up pays about 160 s
for that test, and the timed `graphql_codegen_ui` test then takes about 1.8 s
(the whole `make test` takes about 17 s warm). The estate lint rule
`nested-cargo-cold-build` checks that each test pass has a preparation with its
own flags.

## Documentation maintenance

Update documentation in the same branch as the behaviour it describes:

- User-facing behaviour belongs in [User's guide](users-guide.md).
- Maintainer workflow or implementation conventions belong in this guide.
- Architecture and rationale belong in [VK design](vk-design.md).
- Path ownership belongs in [Repository layout](repository-layout.md).
- Significant accepted decisions should become Architecture Decision Records
  (ADRs) following the
  [documentation style guide](documentation-style-guide.md).

Keep [Documentation contents](contents.md) synchronized whenever documents are
added, renamed, or removed.

## Maintaining comment replies

Reply host configuration validates `api_origin` through `src/api_origin.rs`.

The binary routes `Commands::Reply` through `src/reply/entry.rs` before
personal authentication. Keep body sources, the reference, the tracking ID,
preview selection and `--posting-credential` on the command line. Only ordinary
preferences enter the subcommand merge. The checked host file independently
supplies credentials or the token pool and the origin. Keep pool path,
placeholder and name validation in `host_config/pool.rs` before any token file
is opened, and pass only the selected token to the REST adapter. The shared
early-mode scanner skips option values and decides whether a parse failure
needs JSON.

Use the injected repository lookup only after the parser has reported a valid
short reference with no explicit repository. The reply-specific adapter
preserves discovery failures so an unreadable fetch record cannot silently
select a fork.

The reply service owns the `ReplyApi` port. Only the REST adapter and tests
implement it. Keep composition and duplicate placement independent of HTTP, and
keep the only write in the service's dispatch path. Redirect and retry features
stay disabled. The reply client uses Hyper, `hyper-timeout` and bundled WebPKI
roots. Keep octocrab's native trust settings for `resolve` per
[ADR 0005](adrs/adr-0005-isolate-reply-transport.md). Unix private-file and
body readers use `open_file` to reject non-regular handles.

The binary shares timeout parsing, early argument scanning and signal handling
between `watch` and `reply` through `src/cli_common/`. Each command owns its
defaults and diagnostic framing. Only the binary entry point selects the
telemetry installer. Use the local test recorder for assertions on metrics.

The entry point supplies the clocks, deadline, UUID generator and a single
cancellation listener. Clones of the shared future keep termination observable
between stages. The output adapter converts service completions into result
documents. The runtime adapter bounds each stage and records its duration.
Reuse it for reply stages only. The host adapter injects a one-shot account
lookup into lifecycle policy. The target read returns a parsed server time with
the comment. `Listing::All` supports explicit tracking checks, while
`Listing::Recent` requires that date to reconcile an uncertain write. Do not
infer a missing date from local time. The API adapter counts requests for
presentation. The service compares failure categories, and `entry::exit_code`
alone assigns process exits.

Only the runtime adapter and test fakes implement `service::Stages`. The
runtime adapter enforces one deadline and observes each operation. The entry
adapter handles same-author warnings and records the final write state. Keep
permission bits in the host diagnostic path.

The service owns `PostAttempt` for the lifetime of one attempted write. Its
`ReplyApi::prepare_post` port builds a future without sending bytes; the
service marks dispatch inside the bounded stage immediately before polling that
future. The adapter records HTTP 201 or a definite refusal before reading the
response body, and retains only a validated reply URL. Cancellation consults
this state even when the transport future is dropped. Keep it local to the
invocation. Represent failures, remote write state and recovery results with
the typed `FailureClass`, `WriteState` and `Reconciliation` enums in
`src/reply/outcome.rs`. Attach `RecoveryContext` once when the command
completes. Produce string labels only at diagnostic and telemetry boundaries;
let `entry::exit_code` own the exhaustive exit-code match. Translate REST
account types, the bot login suffix and deleted authors in `api/parse.rs`; pass
author facts and the normalized mention name to `core.rs`. The former REST
adapter-local `author_kind` function and its test-only re-export were removed.
For tracing, use `VK_REPLY_TRACE=1` in human mode. Only the reply entry point
installs the `metrics-util` debugging recorder for this mode. Inspect
`vk_reply_attempts_total` and `vk_reply_stage_duration_seconds` on stderr. The
entry point buffers up to 16 KiB of traces and uses a short-lived thread for
each final stderr write. A stalled descriptor belongs to the process until
exit. Diagnostics have 100 ms grace and optional traces use at most 100 ms
within the deadline. The executable tests check metric values, stage names,
redaction and JSON isolation. Unix signal tests wait for the loopback service
to receive a specific request before sending `SIGTERM` to the owned child.

Run `cargo test --test reply_cli` for early failures and
`cargo test --test reply_bdd` for executable scenarios. The latter binds
`tests/features/reply.feature` with `rstest-bdd` and supplies private fixture
files, a simulated GitHub CLI and a loopback HTTP service to the child. Assert
request order, stored content, exit status and output framing. Never use live
credentials or post to GitHub in these tests.

The reply process status policy lives in `src/reply/entry/exit_code.rs`. The UI
suite includes this production match with an additional failure category, so
introducing a wildcard would invalidate its compile-fail contract. Keep this
adapter limited to translating domain categories to exit codes.

## YAML and workflow linting

`make lint` runs `make yamllint`, which lints every tracked YAML file strictly,
and `make actionlint`. `.yamllint.yml` extends the estate base in
`.yamllint-estate.yml`. CI installs both tools with the shared
`install-yaml-lint` action.
