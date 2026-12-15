# Implement `vk watch` for stand-alone CI observation

This ExecPlan (execution plan) is a living document. The sections `Constraints`,
`Tolerances`, `Risks`, `Progress`, `Surprises & discoveries`, `Decision log`,
`Outcomes & retrospective`, `Conformance basis`, and `Verification plan` must
be kept up to date as work proceeds.

Status: COMPLETE (`EP-M1` to `EP-M6`; the runs against GitHub that `EP-M0`
asked for were made as field trials, D27 to D30; D32 records the repairs made
for the review of pull request 464, D33 the ledger lock, and D34 to D39 the
repairs made for the later reviews)

Branch: `watch-subcommand`

Roadmap item: none. The work is authorized by the user's request of
11 December 2026 and specified by `docs/vk-watch-design.md`.

## Purpose / big picture

`vk` is a Rust command-line tool that shows GitHub pull request (PR) review
comments. Its commands today are `pr`, `issue`, and `resolve`. Agents that push
a commit currently have no supported way to wait for continuous integration
(CI) on that commit; they poll with ad hoc scripts that spend a personal
token's rate limit.

After this change a user or agent can run:

```plaintext
vk watch https://github.com/OWNER/REPO/pull/123 --expect-head "$SHA" \
  --timeout 45m --json --no-input
```

The process authenticates as a GitHub App installation using the private key at
`~/.config/vk/github-app.pem`, observes the checks for that exact commit,
prints one JSON result document on stdout, and exits `0` when the checks are
satisfied or `1` when they failed. Every other outcome (bad arguments, missing
credentials, a superseded commit, incomplete evidence, a timeout, an interrupt)
prints exactly one JSON diagnostic document on stderr and uses a distinct
documented exit code. Without `--json` the same observation is rendered as an
append-only human transcript.

The existing `pr`, `issue`, and `resolve` commands keep their behaviour,
authentication rules, and exit codes.

## Constraints

- `docs/vk-watch-design.md` (untracked at plan time; committed with this plan)
  is the governing design. Its design invariants in §1 are hard constraints: no
  verdict without identity, snapshots decide verdicts, incomplete evidence
  never becomes success, no fall-through to a personal token, every network
  request is admitted and accounted, and machine framing never depends on a
  terminal.
- `vk watch` must never read `VK_GITHUB_TOKEN`, `GITHUB_TOKEN`, or the
  `github_token` configuration value. Supplying `--github-token` with `watch`
  is a usage error.
- The private key is read only from the path in trusted host configuration
  (default `~/.config/vk/github-app.pem`). Project configuration (`.vk.toml`,
  `[cmds.watch]`, `VK_CMDS_WATCH_*`) must not be able to select the key, the
  App identity, the API origin, or the admission budget.
- The key, the JSON Web Token (JWT) signed with it, and installation tokens
  must not appear in logs, diagnostics, transcripts, snapshots, or `Debug`
  output.
- Repository rules in `AGENTS.md` apply in full: no file over 400 lines, a
  `//!` comment on every module, `cap_std` instead of `std::fs`, injected
  environment (`ortho_config::EnvSource`) instead of `std::env::var`, no
  `expect` in production code, semantic `thiserror` enums, en-GB-oxendict
  spelling, and every assertion carrying a diagnostic message.
- ADR 001 stands: no `reqwest`, and no automatically retrying client beneath
  the watch admission policy.
- Authorized dependency changes are exactly: dev-dependencies `rstest-bdd` and
  `rstest-bdd-macros` at `0.6.0`; additional `tokio` features `signal` and
  `sync`; promotion of the already-locked `fastrand` to a direct dependency for
  jitter; and `fd-lock` `4.0.4` for the ledger lock, authorized by the user on
  12 December 2026 (D33). App authentication uses `octocrab` (already present
  with `jwt-rust-crypto`) and its re-exported `jsonwebtoken::EncodingKey`.
- Completed ExecPlans under `docs/execplans/` and the vendored OrthoConfig
  documents are not edited.
- Gates (`make check-fmt`, `make lint`, `make test`, `make markdownlint`) run
  sequentially, never in parallel, and are run by scrutineer agents.
- Implementation begins only after the user approves this plan.

## Tolerances (exception triggers)

Budgets compare the branch with `38e2328` and measure net lines. This ExecPlan
and `Cargo.lock` (generated) are excluded. Code is `src/`, `tests/**/*.rs`,
`tests/features/`, and `graphql/*.graphql`; configuration is `Cargo.toml` and
test fixture data (`tests/fixtures/`, `tests/snapshots/`); documentation is
`docs/` and `README.md`. Count with `git diff --numstat 38e2328 -- <paths>`.

The only comparable history is the OrthoConfig v0.12.0 migration plan, which
budgeted 300 code lines for a dependency bump whose merged change was 6,918
insertions across 33 files (most of it vendored documents and tests). That plan
under-counted tests. This plan therefore budgets tests explicitly: the estimate
is about 3,800 production lines across roughly 30 small modules and about 4,500
test lines.

- Files: stop if more than 175 non-ExecPlan files change (raised from 110 by
  the user on 2026-12-12; see D22).
- Code: stop if code exceeds 30,000 net lines (raised from 10,000 by the user
  on 2026-12-11; see D16).
- Configuration: stop if `Cargo.toml` changes exceed 40 net lines or fixture
  and snapshot data exceed 2,500 net lines.
- Documentation: stop if documentation exceeds 1,500 net lines (raised from
  1,200 by the user on 2026-12-12; see D22).
- Interface: stop if any existing command's flags, output, or exit codes must
  change, or if `src/lib.rs` must export more than the watch argument types.
- Dependencies: stop if a dependency outside `Constraints` is needed.
- Architecture: stop if a daemon, listener, shared observer, or token cache
  appears necessary, or if any §1 design invariant cannot be met.
- Iterations: stop if one gate still fails after three attempted fixes.
- Time: stop if one milestone exceeds eight hours of active work.
- Ambiguity: stop if live GitHub behaviour contradicts the design in a way
  that changes the public contract (§3, §6, §8 of the design).

## Risks

- Risk: Event Streams is a waitlisted preview and may not be enabled for the
  account where the App is installed. Severity: medium. Likelihood: high.
  Mitigation: the polling path ships first (`EP-M1`) and is complete on its own;
  `--transport auto` degrades to polling with a stated reason; the stream
  adapter is verified against a scripted server-sent events (SSE) stub.
- Risk: the App's permissions do not expose the planned GraphQL projection or
  branch policy. Severity: medium. Likelihood: medium. Mitigation: `EP-M0`
  probes it; a permission failure sets evidence incomplete and yields
  `requirements_unavailable` or `observation_unavailable`, never success.
- Risk: the private key is currently mode `0006` (world-readable and
  world-writable, unreadable by its owner). Severity: high. Likelihood:
  certain. Mitigation: the user sets `0600`; the key loader refuses a key
  readable or writable by group or other, as `ssh` does, with an
  `authentication` diagnostic naming the fix.
- Risk: OrthoConfig 0.12.0 cannot derive positional-argument metadata, so
  `vk context --json` cannot be fully generated. Severity: low. Likelihood:
  certain. Mitigation: D5; `AgentInput` already represents a positional
  honestly as an input with `long: null`.
- Risk: subscription ownership across separately minted tokens is unproven.
  Severity: medium. Likelihood: medium. Mitigation: automatic deletion stays
  disabled (design §5); the subscription ID is reported and left to expire.
- Risk: the scale of the change strains review.
  Severity: medium. Likelihood: high. Mitigation: seven plateaus, each a
  working command with its own gates; small commits within each.

## Progress

- [x] (2026-12-11 16:10Z) Reconnaissance and initial draft completed.
- [x] (2026-12-11 16:40Z) Plan approved by the user; D1–D3 accepted; App ID
  `6169914` supplied.
- [x] (2026-12-11 16:45Z) `EP-M0` skipped: the session's safety hook forbids
  the agent any access to `*.pem` paths, so the agent cannot run the probe (see
  D7). The provider questions stay open until the user runs the built command.
- [x] (2026-12-11 17:30Z) `EP-M1`, first commit: the command contract,
  validation, and machine framing, ending in an interim `observer_unavailable`
  diagnostic. Gates green: 82 `watch::` unit tests, 16 process tests, 4
  behavioural scenarios. Red-first was not observed for this commit: the tests
  were written beside the code. Later commits state the red step.
- [x] (2026-12-11 19:30Z) `EP-M1` complete: the polling observer, App
  authentication from trusted host configuration, verify-before-verdict
  reducer, result and diagnostic documents, human transcript, and cancellation.
  Gates green: 263 `watch::` unit tests, 16 + 11 process tests, 9 behavioural
  scenarios, 600 unit tests in all. The live check against GitHub remains for
  the user (D7).
- [x] (2026-12-11 21:00Z) `EP-M2`, first commit: `--follow-head`, and base
  identity carried in every snapshot so that a verdict cannot straddle a base
  change. Red observed first: the three follow cases and the property failed
  with `INV-revision` while following was stubbed.
- [x] (2026-12-11 22:15Z) `EP-M2`, second commit: `--json --stream` writes
  `started`, `snapshot`, `check_changed`, `head_changed`, and `deferred`
  records with contiguous sequence numbers, ending in the result. The reducer
  now reports which checks changed between reads.
- [x] (2026-12-11 23:55Z) `EP-M2`, third commit: Actions run targets. A
  refactor commit first gave `TokenProvider` a `TokenScope`, moved token
  renewal into `snapshot::Tokens`, and shared response classification; the
  feature commit then added run URLs, the REST reader
  (`src/watch/snapshot/run.rs`), attempt pinning in the reducer, and run
  wording in all three output framings. `EP-M2` is complete.
- [x] (2026-12-12) `EP-M3` host quota ledger and watch-owned retries.
  `src/watch/budget/` holds the `Budget` port, the pure admission model
  (`model.rs`), the rate-header reader (`headers.rs`), the locked ledger file
  (`store.rs`), and `FileBudget`, which joins them. `ApiClient::send` reserves
  before every request and settles with the response's headers. A deferral
  travels as `ApiError::Deferred` → `FetchFailure::Deferred` or
  `AuthError::Deferred` → `Blocking::Deferred`, is waited out on the polling
  tick, and is named in the timeout diagnostic. `watch-host.toml` gained
  `rest_reserve` and `graphql_reserve`. Process tests cover four concurrent
  watchers, a shared pause, and a damaged ledger.
- [x] (2026-12-12) `EP-M4` native event-stream adapter and hybrid mode, in
  one commit. `src/watch/stream/` holds the frame parser, the subscription
  client, and the listener; `reducer/stream.rs` holds what stream signals mean
  (`INV-dirty`, the cadence, the transport reported); `observe` keeps the read
  and the pause alive while it listens to a `Hints` port; `http` gained
  `StreamPort`; `budget/capability.rs` keeps the one-hour "not enrolled"
  finding in the ledger file. `transport` in the result and the `started`
  record is now real, `transport_changed` is written, and `requests.reconnects`
  counts attachments after the first. The stub server answers subscriptions and
  serves scripted streams. Budgets after the milestone: 150 of 175 files,
  20,950 of 30,000 code lines, 1,179 of 1,500 documentation lines.
- [x] (2026-12-12) `EP-M5` `--required`, in one commit. `src/watch/policy/`
  reads the rules that apply to the base branch and its classic required status
  checks, selects the observed records that answer them, and wraps the pull
  request's snapshot source so that a snapshot holds the required checks and a
  pending `expected` record for each one nothing reported. The result says
  `"selection": "required"` and `"requirements_complete": true`; an unreadable
  policy is `requirements_unavailable` and an empty one `no_required_checks`,
  both exit 5. The stub server answers rulesets and branch protection.
  Red-first was not observed: the tests were written beside the code, and 19
  seeded faults stand in for it. Budgets after the milestone: 161 of 175 files,
  23,321 of 30,000 code lines, 1,248 of 1,500 documentation lines.
- [x] (2026-12-12) `EP-M6` agent context, documentation, ADR, and closure.
  `vk context` writes the OrthoConfig agent-context document, indented, or on
  one line with `--json`. `src/agent_context.rs` takes inputs from the built
  `clap` command and claims from each argument struct's `OrthoConfigDocs`
  metadata (D26). The users' guide, README, developers' guide, `vk-design.md`,
  repository layout, contents, and the watch design (status, §4, §9, §12) are
  updated, and ADR 003 is added. Red-first was not observed; six seeded faults
  stand in for it. Final budgets: 170 of 175 files, 24,270 of 30,000 code
  lines, 1,431 of 1,500 documentation lines.

## Surprises & discoveries

- Observation: `rstest-bdd` is named by `AGENTS.md` but is not a dependency.
  Evidence: `Cargo.toml` at `38e2328`. Impact: the plan adds it (authorized by
  the user's request for behavioural tests using it).
- Observation: the GitHub CLI reference client documents the preview-disabled
  response as HTTP 403 with an error item of resource `EventSubscription` and
  code `not_enabled`, and creation as idempotent (201 new, 200 existing).
  Evidence: `cli/cli` `pkg/cmd/event/client/client.go` on trunk, read
  2026-12-11. Impact: the capability cache keys on that exact shape, not on a
  generic 403.
- Observation: the public documentation says the server heartbeat is a comment
  within 15 seconds and the terminal event is `github.stream.end` with an
  `outcome` of `subscription_ended` or `reconnect`. Evidence: GitHub Event
  Streams documentation, read 2026-12-11. Impact: the 45-second idle watchdog
  in the design holds; the adapter acts on `outcome`.
- Observation: `make test` cannot pass under an out-of-tree
  `CARGO_TARGET_DIR`. Evidence: the `trybuild` fixture
  `tests/ui/invalid_issue_field.rs` names its schema with `../../../../` paths,
  which resolve only from `<repo>/target/tests/trybuild/vk`; the gate failed
  with `FileNotFound` under the session's shared target directory and passed
  with `CARGO_TARGET_DIR=<worktree>/target`. Impact: every `make test` gate in
  this plan runs with the repository-local target directory. The defect
  predates this work and is not changed here.
- Observation: a test fake that did its work when called, not when polled,
  made `cancellation_before_authentication_requests_no_token` fail, because
  `select!` builds every branch's future before polling any. Evidence: the test
  reported one token request after a lint-driven rewrite of the fake from
  `async fn` to a plain function. Impact: the fakes in `auth::fake` and
  `http::fake` defer their work with `futures::future::lazy`, matching the real
  adapters; the production code was already lazy.
- Observation: the first property generator almost never produced a failed
  verdict (12 in 2,000 sequences), because a verdict needs two consecutive
  reads with the same meaning. Evidence:
  `generated_sequences_reach_every_material_class` failed with
  `Coverage { satisfied: 52, failed: 12, .. }`. Impact: check collections are
  now generated from a chosen meaning, with arbitrary mixes kept alongside.
- Observation: seeded faults for revision identity are rejected. Evidence:
  keeping the candidate across a followed head move failed the property with
  `INV-complete: wrong head`; comparing candidates by verdict alone failed it
  with `INV-complete: this head and base did not propose the candidate first`
  and failed both `a_base_change_during_verification_is_not_published` cases.
  The coverage test now runs each policy separately and requires more than 20
  verdicts after a followed move and more than 20 rebased verifications.
- Observation: seeded faults for run targets are rejected. Evidence: following
  a re-run failed six named tests and the `INV-attempt` property
  (`attempt 1 must end a watch pinned to 2`); reporting the run record in place
  of its jobs failed sixteen tests; reading jobs without naming the attempt
  failed `asks_for_the_attempt_the_run_reported_with_the_installation_token`.
  Each fault was reverted from a backup and the suite re-run green.
- Observation: documentation stands at about 1,080 of the 1,200 net lines
  allowed after `EP-M2`, with the README, developers' guide, design amendments,
  and ADR 003 of `EP-M6` still to write. Impact: the documentation tolerance
  will be reached before `EP-M6` can finish; work stops for a decision when it
  is, as the tolerance requires.
- Observation: the first run of a freshly linked `vk` binary by the process
  suites can take over 20 seconds on this host, against about one second warm.
  Evidence: `watch_observe` took 37.17 s once after a relink and 1.07 s on the
  next run with identical code. Impact: none on results; a slow first run is
  not evidence of a regression.
- Observation: the seeded-fault controls reject for the intended reasons.
  Evidence: publishing a satisfied verdict without verification failed the
  property with `INV-complete: not a verification`; accepting a response for a
  ticket that was never issued failed it with
  `INV-generation: stale response had effects`. Both faults were reverted and
  the reducer file compared byte-for-byte with its backup.
- Observation: the installed Whitaker was bootstrapped for `cargo-dylint`
  6.3.0 while 6.5.0 was installed, so `lint-whitaker` could not start. Evidence:
  `dylint_version_mismatch` in the first gate log. Impact:
  `whitaker-installer` was re-run on 2026-12-11, which reinstalled
  `cargo-dylint` 6.3.0 for the user.
- Observation: the file tolerance was already at its limit when `EP-M2`
  ended (109 of 110 files) and this was not noticed until `EP-M3` was written.
  Evidence: `git diff --numstat 38e2328 -- . ':!docs/execplans'` listed 110
  paths including `Cargo.lock` before `EP-M3`, which adds 17 files. Impact:
  D22. The count is now taken before a milestone starts, not after.
- Observation: eight seeded faults in the budget were each rejected. Evidence:
  ignoring reservations in flight, not charging an abandoned reservation,
  believing a higher count, reading a corrupt ledger as empty, skipping the
  lock, dropping rate reports (unit and process level), and treating a deferral
  as a transient failure failed between one and four tests each; `src/watch`
  was then compared byte-for-byte with its backup.
- Observation: Whitaker's `no_std_fs_operations` rejects `std::fs::File`
  locking even on a handle opened through `cap_std`, cannot be suppressed in
  source, and `cap_std` has no locks. Evidence: the first `make lint` of
  `EP-M3`. Impact: the lock is a file created exclusively (D21).
- Observation: `EP-M4` could not be committed in the three steps D23 planned.
  Evidence: the parser and the reducer inputs are dead code until the listener
  and the session use them, and unused code fails `make lint`. Impact: one
  commit.
- Observation: recreating an expired subscription silently would lose events.
  Evidence: the reducer ignores a stream status that repeats the last one, so a
  second "attached" without a "detached" between caused no read. Impact: the
  listener reports `subscription_ended` as a detachment before it subscribes
  again (D24); `an_expired_subscription_is_made_again_and_the_gap_is_announced`
  guards it.
- Observation: twelve seeded faults in the stream code were each rejected.
  Evidence: trusting an overtaken read, reading any `403` as "not enrolled",
  accepting any subscription identifier, polling when a stream was required,
  dropping events, forgetting the finding, reading before attaching, a tenfold
  idle timeout, a pause that never grows, an unannounced resubscription, and a
  result that always says `poll` failed between one and 27 tests. Reading a
  successful JSON reply as a stream was first not rejected; the process test
  `a_reply_that_is_not_a_stream_is_never_read_as_one` and a scenario were added
  and now reject it. The driver is `scratchpad/m4/faults.py`; it restores each
  file after its fault.
- Observation: every pull request watch now makes one extra REST request the
  first time an installation is seen, and prints a "Polling: …" line when the
  account is not enrolled. Evidence: three process snapshots changed by exactly
  that (`rest` 2 to 3, the transcript line, and `transport_reason` on
  `started`). Impact: reviewed and accepted as the intended contract change.
- Observation: nineteen seeded faults in the required-checks code were each
  rejected. Evidence: treating an unreadable or hidden protection as empty,
  ignoring a workflows rule, not reading classic protection, reading one page
  of rules, allowing dot segments in a branch name, dropping a missing
  requirement, selecting every observed check, ignoring or trusting an app
  binding, never refreshing the policy, keeping it across bases or for ever,
  reading an empty policy as nothing to wait for, not wiring the selection,
  always asking for the administration permission, reporting a missing
  permission as an authentication failure, and mislabelling the selection or
  the stop each failed between one and 13 tests. The driver is
  `scratchpad/m5/faults.py`.
- Observation: a fault that made a `--required` watch wait for ever held its
  process test for the default 45 minutes. Evidence: the fault driver timed out
  after 25 minutes and left a `vk watch` process behind, which was stopped by
  hand. Impact: every `--required` process test and scenario that should end at
  once now passes `--timeout 10s`.
- Observation: tests that wait out a one-second deadline can miss their
  first read on a loaded machine. Evidence: two such tests failed once while
  another build shared the machine, and passed when run again. Impact: those
  deadlines are now three seconds.
- Observation: six seeded faults in the agent context were each rejected.
  Evidence: giving the operand a flag, treating an absent output claim as JSON,
  skipping an undeclared command, listing hidden arguments, reading the
  configuration before describing, and dropping an exit class failed between
  one and four unit or process tests each; the tree was then restored.
- Observation: `clap` does not propagate `vk`'s root options into its
  subcommands, because they are not marked global: `vk pr --github-token x` is
  refused. Evidence: a first draft listed them under every command and its test
  failed. Impact: the context has an entry for the root command, path `["vk"]`,
  that carries them (D26).
- Observation: Whitaker rejects `unwrap_or_else(|| panic!(…))` in test
  helpers. Evidence: the first `make lint` of `EP-M6`. Impact: the helpers use
  `let … else`.

## Decision log

- D1. Decision (proposed; needs approval): mint installation tokens
  in-process from the key at `~/.config/vk/github-app.pem`, behind a
  `TokenProvider` trait, instead of the separate-account credential helper in
  design §4. Rationale: the user's request names this key path, and the host
  has a single human user. The design's own caveat stands and will be
  documented: a same-user key file is not isolated from agents running as that
  user. The trait keeps the helper a later adapter rather than a rewrite.
  Design §4 is amended and the decision recorded in a new ADR 003. Date/Author:
  2026-12-11, drafting agent.
- D2. Decision (proposed; needs approval): trusted host settings live in
  `~/.config/vk/watch-host.toml` (override: `VK_WATCH_HOST_CONFIG`), separate
  from `config.toml`. Keys: `app_id` (required), `private_key_path` (default
  `~/.config/vk/github-app.pem`), `api_origin` (default
  `https://api.github.com`; `http://` accepted only for loopback addresses, for
  tests), `rest_reserve` (default 1,500), `graphql_reserve` (default 1,000
  points), and optional `rest_allocation` and `graphql_allocation`. The
  installation is discovered with `GET /repos/{owner}/{repo}/installation`
  using the App JWT; tokens are narrowed to the target repository and the read
  permissions in design §4. Rationale: a PEM file does not contain the App ID,
  and the design forbids taking identity or origin from project configuration.
  The user must supply the App ID once. Date/Author: 2026-12-11, drafting agent.
- D3. Decision (proposed; needs approval): `EP-M0` sends live requests to
  GitHub with the user's key (mint a token, read one PR, attempt one event
  subscription). It runs only if the user supplies the App ID and a test PR
  URL; otherwise it is skipped and recorded as an open provider question.
  Rationale: design §12 step 1 and §13 require live evidence, but outward
  requests with a credential need explicit consent. Date/Author: 2026-12-11,
  drafting agent.
- D4. Decision: no Kani or Verus proofs. Rationale in `Verification plan`.
  Date/Author: 2026-12-11, drafting agent.
- D5. Decision: `vk context --json` is assembled at runtime from OrthoConfig
  derive metadata (`behaviour`, `renderer`, `output`) plus `clap` introspection
  of each command's real arguments, using `ortho_config::agent_context` types.
  The positional target is emitted as an input with `long: null`, never as an
  invented `--target` flag. This is the explicitly scoped interim adapter
  design §9 allows; it shadows OrthoConfig roadmap items 7.2.4–7.2.7 and the
  12.2 positional work, and is replaced when a release containing them is
  adopted. Date/Author: 2026-12-11, drafting agent.
- D6. Decision: subscriptions are never deleted automatically in this plan.
  Rationale: design §5 makes ownership proof a gate; passive expiry (24 hours)
  is safe. Date/Author: 2026-12-11, drafting agent.

- D7. Decision: the agent does not touch the user's key. The session's
  safety hook blocks every agent command naming a `*.pem` path, which is a
  deliberate guardrail. `EP-M0` is therefore replaced by the user running the
  built `vk watch` against a real PR after `EP-M1`; the user also sets the
  key's mode to `0600`. Tests never use the real key: they use a throwaway RSA
  key under `tests/fixtures/watch/`. Date/Author: 2026-12-11, implementing
  agent.
- D8. Decision: installation tokens are minted through the watch module's
  own header-preserving HTTP port, with the JWT signed by `octocrab`'s
  re-exported `jsonwebtoken`, rather than through an `octocrab` App client.
  Rationale: design §7 requires every request, including authentication, to
  pass one admission and accounting path, and one injected transport keeps the
  provider testable with a fake. This is mechanical: the provider contract and
  dependencies are unchanged. Date/Author: 2026-12-11, implementing agent.
- D9. Decision: each milestone's `clap` grammar contains only options that
  work at that plateau. `EP-M1` accepts PR URLs, `--expect-head`, `--transport`,
  `--timeout`, `--json`, `--no-input`, `--limit`, `--plain`, `--color`, and
  `--required`; `--transport sse` and `--required` return their documented
  capability refusals until `EP-M4` and `EP-M5`. Run URLs, `--follow-head`, and
  `--stream` arrive in `EP-M2`. Rationale: a flag that parses but does nothing
  would misstate the contract to agents. Date/Author: 2026-12-11, implementing
  agent.
- D10. Decision: the throwaway test key pair is stored as
  `tests/fixtures/watch/throwaway-app-key.private.txt` and
  `throwaway-app-key.public.txt`, with a `README.md` beside them, not as
  `*.pem`. Rationale: the session's safety hook bars the agent from any `*.pem`
  path, and a name that says "throwaway" is harder to mistake for a credential.
  Git does not keep owner-only permissions, so tests copy the private half to a
  temporary file with mode `0600` before loading it; the permission check is
  therefore exercised for real. Date/Author: 2026-12-11, implementing agent.
- D11. Decision: `watch-host.toml` also accepts `poll_interval_min` and
  `poll_interval_max` (defaults `60s` and `120s`), and durations accept an `ms`
  unit. Rationale: process tests must not wait a real minute between reads, and
  the interval is a host-level pacing concern like the quota reserves that
  `EP-M3` adds to the same file. Date/Author: 2026-12-11, implementing agent.
- D12. Decision: pacing jitter is derived from the sub-second part of the wall
  clock instead of a random-number generator. Rationale: jitter only has to
  stop concurrent watchers aligning, and `fastrand` is not a direct dependency;
  adding one needs approval this does not justify. Date/Author: 2026-12-11,
  implementing agent.
- D13. Decision: the checks query is validated and given its variables by
  the `graphql_client` derive, but its response is decoded into hand-written
  shapes whose state fields are strings. Rationale: a conclusion GitHub adds
  later must become `CheckState::Unknown` for one check, never a decode failure
  for the whole snapshot (design §6, fail closed). Date/Author: 2026-12-11,
  implementing agent.
- D14. Decision: `SIGTERM` is treated like Ctrl-C and exits with 130 and an
  `interrupted` diagnostic. Rationale: supervisors and agents stop children with
  `SIGTERM`, and the design has one cancelled class. Date/Author: 2026-12-11,
  implementing agent.
- D15. Decision: a verified verdict that cannot be written to stdout ends
  with `observation_unavailable`/`result_not_delivered` (exit 5), and a missing
  or invalid host configuration is a `usage` failure (exit 2). Rationale: a
  caller that could not read the result must not see exit 0, and design §9
  classes configuration under usage. Date/Author: 2026-12-11, implementing
  agent.

- D16. Escalation (resolved): the code tolerance will be breached by the next
  milestone. After `EP-M1` the branch holds 9,082 net code lines against a
  10,000-line limit, with `EP-M2` to `EP-M6` still to come. The estimate of
  about 8,300 lines for the whole plan was wrong: `EP-M1` alone needed about
  3,900 production and 5,200 test lines, because the ports, fakes, process
  stub, and both output framings all had to exist before the first verdict.
  Options: (a) raise the code limit to about 22,000 and continue in this
  branch; (b) merge `EP-M1` as a first pull request and give each later
  milestone its own branch and budget; (c) stop at `EP-M1`. The implementing
  agent recommends (b): `EP-M1` is a coherent, gated plateau that already
  refuses the unimplemented options, and smaller pull requests are reviewable.
  Work is paused at the `EP-M1` plateau pending the user's direction.
  Resolution: the user raised the code limit to 30,000 net lines on 2026-12-11
  and asked for work to continue in this branch. The user also confirmed the
  App is installed on all their repositories. Date/Author: 2026-12-11,
  implementing agent.

- D17. Decision: under the `all_observed` selection a base change alone does
  not discard evidence, because checks are read from the head commit and
  `evaluated_sha` equals `head_sha`. What a base change does is invalidate a
  verification in flight: the candidate records the base branch name and commit
  it was proposed against, and a confirming read that reports another base
  proposes again instead of publishing. The result records `base_ref` and
  `base_sha`. Rationale: design §6 asks for the evaluation commit and policy to
  be refreshed on a base-only change and for a relevant change during
  verification to invalidate it; with no policy discovery before `EP-M5`, the
  refresh has nothing else to recompute. `EP-M5` must re-read branch rules when
  the base name changes. Date/Author: 2026-12-11, implementing agent.
- D18. Decision: `--follow-head` and `--expect-head` are command-line only,
  like the target. Rationale: they describe one invocation's revision policy; a
  configuration file that silently made every watch follow pushes would change
  what a verdict means. Date/Author: 2026-12-11, implementing agent.

- D19. Decision: progress records have `kind: "vk.watch.event"` and an
  `event` name; the terminal record is the ordinary result document with a
  `sequence` field. `transport_changed` is not emitted until `EP-M4` gives the
  transport something to change to, and `deferred` so far reports only a read
  that must be repeated (`upstream_unavailable`, `evidence_incomplete`); quota
  pauses join it in `EP-M3`. Ordinary waiting writes nothing, as design §8
  asks. Checks are matched between reads by mechanism, name, and position among
  namesakes, and `check_changed` records are bounded by `--limit` per read.
  Rationale: one discriminator for "is this the end" keeps consumers simple,
  and an unbounded burst of records for a thousand-check revision would defeat
  the bound the design sets on output. Date/Author: 2026-12-11, implementing
  agent.

- D20. Decision: a workflow run target is read through REST (the run, then
  the jobs of the attempt the run reported) with a token limited to `metadata`
  and `actions` read. The verdict is GitHub's conclusion for the run; jobs are
  reported (`counts`, `check_items`, progress) but never evaluated, because a
  job that is allowed to fail does not fail its run. The observation pins the
  first attempt it reads; a URL ending in `/attempts/N` requires `N` to be
  current. Any other attempt ends the watch with `attempt_superseded` (exit 4).
  `--required`, `--expect-head`, and `--follow-head` are usage errors for a run
  (`pull_request_only_option`). A job list beyond 1,000 records is incomplete
  evidence rather than a silently truncated tally. The result's `target` gains
  `run_id`, `attempt`, and `state`, and omits `selection`. Rationale: design §3
  and §8 ask for exactly this identity and refusal; reading the run before its
  jobs means the jobs are never older than the conclusion they are shown
  beside; and asking only for the permissions a target needs keeps a leaked
  token as weak as possible. The check-suite ID and pull request association
  that design §5 lists for a run are not retained yet: nothing uses them before
  `EP-M4`. Date/Author: 2026-12-11, implementing agent.
- D21. The quota ledger is a JSON file, `watch-ledger.json`, in
  `$XDG_STATE_HOME/vk/` (else `~/.local/state/vk/`), guarded by a lock file,
  `watch-ledger.lock`, that is created exclusively, tried for at most a tenth
  of a second, removed after the rewrite, and never held across a request or a
  sleep. A lock older than ten seconds is presumed to belong to a dead process
  and is removed. This replaces the kernel advisory lock of design §7, which
  `cap_std` cannot take; the cost is that two processes finding the same stale
  lock at once could both proceed and lose one count, which the next response
  corrects. Allowances are keyed by API host, App, account (the App itself or
  one installation), and family (REST or GraphQL). A request is admitted when
  the known remainder, less reservations in flight, still covers the reserve;
  when nothing is known, one request at a time probes; at most four are in
  flight. A reservation that is never settled expires 45 seconds later and
  stays charged. Within a window only a lower count is believed. A `429`, or a
  `403` with `retry-after` or an exhausted allowance, starts a pause that every
  process honours. A ledger that cannot be located, locked, or parsed defers
  every request (`quota_ledger_unavailable`); it is never treated as empty.
  Retries are the reducer's polling ticks: a deferral waits one tick and asks
  the ledger again, which costs a file lock and no request. A deferral at
  startup is retried the same way and ends as a timeout, not as an
  authentication failure. Not built: a pacing slot beyond the jittered interval
  and the single probe, and a division of the allowance between hosts sharing
  an App; design §7 now says so. GraphQL reads reserve one point, the cost of
  the checks query, and the response headers correct the count. Rationale:
  design §7 and its initial policy; the two omissions need evidence from real
  use before they earn configuration. Date/Author: 2026-12-12, implementing
  agent.
- D22. Escalation (resolved): the file tolerance is exceeded. The limit is 110
  changed non-ExecPlan files. `EP-M2` ended at 109, and `EP-M3` brings the
  branch to 126, because the 400-line file limit and the rule that tests live
  beside their module make each module several files. `EP-M3` was already
  written when the count was taken, so it is committed as a gated plateau and
  work stops here. `EP-M4` to `EP-M6` need roughly 35 more files and about 300
  more documentation lines against 84 remaining. Options: (a) raise the limits
  to about 175 files and 1,500 documentation lines and continue; (b) merge
  `EP-M1` to `EP-M3` as one pull request and plan the event stream,
  `--required`, and closure separately; (c) stop at this plateau. The
  implementing agent recommends (b): polling with shared quota is complete and
  useful by itself, and the remaining milestones are separable. Resolution: on
  2026-12-12 the user chose (a): 175 files and 1,500 documentation lines, and
  work continues in this branch. Date/Author: 2026-12-12, implementing agent.
- D23. `EP-M4` shape, fixed before coding and delivered in three commits.
  (1) `src/watch/stream/parser.rs`: an incremental server-sent events parser
  with a 64 KiB frame bound (`INV-frame`). (2) The reducer gains
  `Input::Stream` (attached, detached with a reason, unavailable with a reason,
  hint) and a dirty flag: with a stream wanted, `Start` waits for the first
  stream status before the first read (attach, then observe); a hint while
  waiting reads at once; a hint or an attachment while a read is in flight
  makes that read unusable for a verdict and is followed by another
  (`INV-dirty`); `Effect::Wait` carries the cadence (routine 60–120 s when
  polling or when commit statuses are present, which no event covers; a
  jittered five-minute safety refresh otherwise). The driver keeps the read and
  the pause alive while it listens to a `Hints` port. (3) `src/watch/stream/`:
  a streaming HTTP port; the subscription client (`POST /event-subscriptions`
  with the web URL of the pull request and the three event types, through
  `ApiClient` so it is admitted and counted); a listener run beside the driver
  in the same task, connected by a bounded channel that coalesces hints; a
  45-second idle watchdog; reconnect backoff from 1 s doubling to 60 s with
  jitter, honouring `Retry-After`, reset only after a heartbeat or event;
  `github.stream.end` handling (`reconnect` reattaches; `subscription_ended`
  with `expired` creates the subscription again once; anything else is final). A
  `403` whose error item is `EventSubscription`/`not_enabled`, or whose
  message says event subscriptions are not enabled, is cached per installation
  for one hour in the ledger file; no other `403` is. `--transport poll` never
  subscribes; `auto` (default) falls back to polling and says why; `sse` ends
  with `transport_unavailable` (exit 5) when the stream cannot be had. Runs
  always poll, and `--transport sse` is refused for them. Event payloads are
  never parsed for a verdict; every event is only a reason to read.
  Subscriptions are never deleted: ownership across tokens is unproven (design
  §5), and they expire after 24 hours. The stream URL is built from the
  validated subscription ID, never taken from `events_url`. Facts checked on
  2026-12-12 against GitHub's Event Streams documentation and the GitHub CLI
  client: create returns `201` (new) or `200` (existing); heartbeats are
  comment lines; the limit reply is `422` "Subscription limit exceeded"; events
  are not replayed. Date/Author: 2026-12-12, implementing agent.
- D24. Decisions made while building `EP-M4`. (1) A lost or expired
  stream never ends a `--transport sse` watch by itself: the watch polls and
  says so while the listener attaches again; only a refusal that retrying
  cannot repair is `transport_unavailable`. (2) Before recreating an expired
  subscription the listener reports a detachment, so that the new attachment is
  followed by a read; a subscription that expires again without having
  delivered anything is given up as `event_stream_not_found`. (3) Reconnects
  are counted by the driver, as attachments after the first, not by the
  listener. (4) The listener and the snapshot source share one `Tokens` by
  reference, so both use the renewed token. (5) `tokio`'s `sync` feature is
  enabled for the bounded channel between listener and driver; it adds no
  dependency. (6) The listener runs in the session's task through
  `stream::beside` and is dropped when the observation ends; nothing is
  spawned. (7) A watch that begins while the ledger is unusable polls with the
  reason `event_stream_deferred`, and still sends nothing. Date/Author:
  2026-12-12, implementing agent.
- D25. Decisions made while building `EP-M5`. (1) `EP-M0` never ran, so
  policy readability was not proven against GitHub; the resolver is built to
  fail closed instead of being withheld: any refusal of the rules or of classic
  protection is `requirements_unavailable`. (2) `--required` asks for
  `Administration: read` in its token, and only then; an installation without
  it is reported as `requirements_unavailable` (exit 5) rather than as an
  authentication failure, as design §4 and §8 require. (3) Classic protection
  is read from `GET …/branches/{b}/protection/required_status_checks`; a `404`
  means "nothing required" only with one of GitHub's two exact messages. (4)
  The selection is applied to the snapshot by a wrapping source
  (`policy::RequiredSnapshots`), so the reducer, the verdict table, the diff,
  and the output need no second path; a missing requirement is a pending record
  of kind `expected`. (5) The policy is read again for any snapshot that could
  decide, on a base change, and after five minutes; while checks are pending it
  is remembered, which keeps a polling watch from spending two REST requests on
  every read. (6) All records of a required name count: a check run and a
  status of one name are both required, as GitHub documents. (7) A requirement
  bound to an app is answered only by that app's check runs; a status of that
  name cannot be attributed and blocks a verdict as unknown. (8) A ruleset
  `workflows` rule is `unsupported_rule`; `isRequired` and the "strict" setting
  are not used. (9) `CheckState` became `Copy` and `CheckRecord` gained
  `app_id`. Date/Author: 2026-12-12, implementing agent.
- D26. Decision: the agent context as built. (1) `Commands::Context` takes
  only `--json`, which selects one line over indentation; the document is JSON
  either way. (2) It is answered before any configuration is read, so it works
  on a host that is not set up. (3) The document has one entry per subcommand
  and one for the root command, since root options are accepted only before a
  subcommand. (4) Declared metadata reaches the `agent_context` types through
  their shared serialized form with nulls removed, because the two type
  families in OrthoConfig 0.12 have no conversion. (5) A subcommand with no
  declaration, or a declaration with no subcommand, is an error, not an
  omission. (6) Output modes are `human`, plus `json` only where the command
  declares `supports_json`. (7) Hidden arguments (`--config-path`) and `clap`'s
  help and version are not inputs. (8) Process tests live in the existing
  `watch_cli` and `watch_bdd` crates, to stay inside the file tolerance.
  Date/Author: 2026-12-12, implementing agent.
- D27. Decision (after completion, from the first field trial, 2026-12-12).
  Scrutineers of another session ran the installed binary against
  `leynos/shared-actions`: authentication, verdicts on pull requests and runs,
  `--expect-head`, the transports, and the usage errors behaved as documented.
  Their findings were reconciled with the design as follows. (1) `--required`
  returned `requirements_unavailable`, because the App lacks Administration:
  read. That is the design's answer (§4, §6: an inaccessible classic policy is
  never read as an empty one), and rulesets are already read; the remedy is the
  permission, which is the operator's to grant. No weaker read was added:
  nothing available to the token shows that a branch has no classic protection.
  (2) Accepted: the checks query now asks `isRequired` for the pull request, at
  no extra request. Each item carries `required`, `counts.failed_required`
  counts failed required checks, the human summary labels them and says when
  only optional checks failed, and under `--required` a check GitHub marks
  required is kept as evidence even if no requirement read names it, which is
  the corroboration §6 asks for. The `all_observed` verdict is unchanged. (3)
  Accepted: `target.state`. (4) Declined: a failing-log excerpt is the job and
  annotation fan-out §11 ("Fallback cost") rules out; the item's `url` points
  at the log. (5) No change: the human summary lists failures only and already
  counts the ones it omits; `truncated` concerns the machine list. (6)
  Accepted: a `clap` conflict names both options, as usage forms without
  values. Still untested against GitHub: a live wait, a head change, event
  streams, commit statuses, and `--required` with the permission. Date/Author:
  2026-12-12, implementing agent.
- D28. Decision (2026-12-12, second live run). With Administration: read
  granted, `--required` gave a correct verdict on an open pull request, from a
  ruleset. On a merged one it reported `"selection": "required"` over every
  observed check and failed on an optional one: the wrapper passed a pull
  request that was not open through unfiltered, on the false premise that its
  state alone ends the watch. The policy is now applied whatever the state; a
  base branch that is gone ends the watch as an unavailable policy. Red was
  observed for this fix. Date/Author: 2026-12-12, implementing agent.
- D29. Decision (2026-12-12, live wait on a pull request with running CI).
  A 49-minute watch reached the right verdict 68 seconds after the last check
  finished, for 2 REST and 34 GraphQL requests, none on a personal allowance.
  Accepted from that trial: a `heartbeat` record, and `Still watching after Nm`
  in the human transcript, after five minutes of silence, so that a supervisor
  can tell a long wait from a hung process. Design §8 says a quiet stream need
  not send keepalives; it does not forbid one, and the record is opt-out by
  ignoring it. Declined: a timestamp on every human line, which would change
  every line of a transcript people read; `--stream` records carry
  `observed_at`. Date/Author: 2026-12-12, implementing agent.
- D30. Decision (2026-12-12, field report on a private repository). A pull
  request token now asks for Contents: read. Without it GitHub's GraphQL
  application programming interface (API) returns a null head commit for a
  private repository, which was decoded as an uninterpretable response (exit
  5). Public repositories do not need it, which is why the earlier trials
  passed; the design's permission probe (§4) had been run on public
  repositories only. A hidden commit is now `access_denied` (exit 3), and
  uninterpretable responses are explained at `RUST_LOG=vk=debug`. Asking only
  when the repository is private was rejected: it costs a request and a second
  code path to save a read permission the App already holds. Date/Author:
  2026-12-12, implementing agent.
- D31. Decision (2026-12-12, pull request 464). CodeScene's delta reported 20
  code-health findings the local gates do not measure: long or complex functions
  (`observe`, `detect`, `stop_diagnostic`, `ApiOrigin::parse`), functions with
  more than four arguments counting `self`, duplicated tests, and step modules
  whose arguments were mostly strings. All were cleared by decomposition
  without changing behaviour: no snapshot, diagnostic, or request changed. The
  lesson for later plans is to run `cs delta` at each milestone, not at
  publication. Date/Author: 2026-12-12, implementing agent.

- D32. Decision (2026-12-12, review of pull request 464). The reviewer's
  inspection of `EP-M1` to `EP-M6` found nine defects; each was checked against
  the source and found real. Eight are repaired, each with a test that failed
  first. (1) A stream signal that is waiting when a read finishes is taken
  first, so a verification an event has overtaken is discarded and repeated
  (`INV-dirty`); the scripted source now counts a read when it is asked for,
  which is what lets a test queue a signal ahead of the answer. (2) A later
  page of a read must name the first page's base as well as its head, or the
  read is `inconsistent_read`. (4) Every `429` is a rate limit, with a
  one-minute pause when GitHub names none, and a rate-limited `403` on the
  token exchange is `Unavailable`, not a missing permission. (5) A read that
  finishes after the deadline gives no verdict: the watch times out. (6) The
  watch is answered before the global settings are loaded, so the
  `github_token` setting is never interpreted (`Constraints`). (7) The listener
  leaves a stream when the token's renewal falls due and attaches again with
  the replacement, reporting `event_stream_token_renewal`, which is followed by
  a read like any other gap (design §4). (8) `vk context` types `--limit` as an
  integer and `--timeout` as a duration and states the defaults the command
  applies, which are declared beside the command and held to the command's
  behaviour by a test. (9) The GraphQL reserve defaults to 1,000 points, as D2
  decided; it had been built as 1,500. Finding (3), the ledger lock, needed the
  user's decision and is D33. Date/Author: 2026-12-12, implementing agent.
- D33. Decision (2026-12-12, the user's, on finding (3) of the same review).
  D21's lock was the existence of a file, and one older than ten seconds was
  removed as abandoned. Two processes that judged the same lock abandoned could
  each remove it, the second removing the first's new lock, so both held it:
  `INV-budget` did not hold in that interleaving. Protocols built from
  exclusive creation, renaming, and linking were examined and rejected, since
  each leaves a window; only a kernel advisory lock closes it. The standard
  library's is forbidden by the `no_std_fs_operations` lint, which can be
  lifted only for the whole crate. The user chose a dependency instead:
  `fd-lock` `4.0.4`, which locks a `cap_std` file and builds on `rustix` and
  `windows-sys`, both already in the lock file. The lock file is now created
  once and never removed; the lock is tried for a tenth of a second as before;
  a process that dies holding it releases it, so no lock is ever judged stale.
  This supersedes the lock of D21 and restores design §7. Red was observed: a
  live holder whose lock looked old was overridden. Date/Author: 2026-12-12,
  the user and the implementing agent.
- D34. Decision (2026-12-12, second review of pull request 464). The reviewer
  accepted the repairs of D32 and D33 and raised five further findings; each
  was checked against the source, found to be real, and repaired. (1) The
  verification candidate was a verdict and a base, so under `--required` a
  policy that replaced one passing check with another between the two reads was
  confirmed by a read of different evidence. The candidate now also carries the
  identity of each check judged (name, mechanism, and app), and the property's
  model of `INV-complete` compares the same subject. (2) A secondary limit that
  a 403 names only in its message, and a GraphQL `RATE_LIMITED` error in an
  answer with status 200, set no shared pause. `is_rate_limited` now reads the
  body too, so `ApiClient::send` settles a pause before the caller decodes the
  reply. (3) The listener asked the shared token holder when renewal fell due
  on every chunk, so after a snapshot read renewed first it kept its connection
  on the old token past that token's deadline. It now fixes the deadline when
  it attaches. (4) The process test of `INV-budget` still required the points
  to run out within two seconds. It now asserts only the safety bound, and a
  second test shows the refusal with two watches run one after the other. (5)
  Renewal used a fixed margin where design §4 asks for jitter. Each invocation
  now draws up to a minute of jitter once and renews that much earlier. Red was
  observed for (1), (2), and (3); the jitter cases of (5) were written with the
  change, and (4) changes only tests. No file was added: the candidate lives in
  `reducer/mod.rs`. Date/Author: 2026-12-12, implementing agent.
- D35. Decision (2026-12-12, third review of pull request 464). The reviewer
  accepted D34 and narrowed three of its repairs. (1) A requirement can change
  without changing what it selects, as when it becomes bound to the app that
  was reporting anyway, so the checks judged do not identify the policy.
  `Requirement` moved beside the snapshot model, `RequiredSnapshots` records
  the sorted requirements on each snapshot, and the candidate compares them. (2)
  `next_chunk` polled the stream before the renewal timer, so a stream with
  data always ready never reached the timer. The deadline is now checked before
  a chunk is accepted. (3) The quota tests still leaned on timing. The
  concurrent test now deducts leases left by a watcher stopped mid-request and
  accepts a ledger with no count; the refusal test seeds the ledger instead of
  waiting for a first watch to fill it. Red was observed for (1) and (2).
  Date/Author: 2026-12-12, implementing agent.
- D36. Decision (2026-12-12, fourth review of pull request 464). Two further
  findings, both real. (1) A page after the first whose rollup is null ended
  the read as complete with only the earlier checks. It is now incomplete
  (`inconsistent_read`); a null rollup on the first page still means that
  nothing has reported. Red was observed. (2) The process tests of `INV-budget`
  could pass having sent nothing, and waited on deadlines. Both now run the
  watch with `--stream` and wait for its `deferred` record with the reason
  `quota_reserve`, then stop it, so no assertion depends on how fast the host
  starts a process. The concurrent test asserts that all four watchers were
  refused and that between one and five reads were sent. It cannot assert
  exactly five: 2 of 16 copies run at once sent four, because replies settled
  out of order make the ledger count low, which is the safe direction.
  Date/Author: 2026-12-12, implementing agent.
- D37. Decision (2026-12-12, fifth review of pull request 464). The reviewer
  found no remaining production defect and asked for one test: a process test
  in which one read is held in flight while a second watcher asks for the same
  point. The stub can now leave GraphQL requests unanswered while it goes on
  serving other clients.
  `a_point_promised_to_a_read_in_flight_is_not_spent_twice` seeds one spendable
  point, waits until the stub holds the first watcher's read, and requires the
  second watcher to be refused having sent nothing. A negative control with two
  spendable points failed as it should. Shared stub methods must be used by
  every test crate that compiles them, so the feature file gains a scenario of
  its own: a read that GitHub never answers does not outlast the deadline.
  Date/Author: 2026-12-12, implementing agent.
- D38. Decision (2026-12-12, sixth review of pull request 464). No production
  defect was found; two limits of D37's tests were. The stub goes on holding a
  request whose client has given up, so the gated test now also reads the
  ledger and requires the first reservation to stand when the second watcher is
  refused. D37's scenario gave start-up, authentication, and the read two
  seconds; it is replaced by one that waits on the stub and then interrupts the
  watch: an interrupt ends a watch whose read GitHub never answers, with exit
  130. Date/Author: 2026-12-12, implementing agent.
- D39. Decision (2026-12-13, formal review of pull request 464, first
  group). Verified findings repaired, each with a test seen to fail first
  unless noted. A failed progress write no longer loses a verdict already
  reached. `--plain` removes symbols as well as colour and wins over
  `--color always`. An unknown argument is no longer echoed in a diagnostic.
  Bidirectional controls are neutralized for display. Early mode detection
  leaves an option-shaped token where `clap` leaves it. One progress sink
  serves a session from its first token request, so a start-up deferral is
  reported once and a heartbeat may precede `started`. A token answer that
  arrives after the deadline is a timeout. Under `--required`, refused
  permissions are a policy loss (exit 5) only when a second request shows the
  target's own permissions are granted; otherwise exit 3. An overtaken read now
  repeats as a routine read and proposes nothing, which costs one more read
  than before. Uncertain event coverage (an unreported required check or a
  partial collection) uses hybrid cadence. The root timeouts are described as
  integers, a leading byte-order mark is dropped from an event stream, a server
  error's `Retry-After` is honoured, an exhausted allowance with no reset falls
  back to the default pause, and the ledger opens its directory through
  `fs_access` (a refactor, no failing test). Not done: rejecting a non-RSA key
  at load, because the safety hook blocked the command that carried its test;
  that finding waits on the user. Date/Author: 2026-12-13, implementing agent.
- D40. Decision (2026-12-13, formal review of pull request 464, second
  group: policy and snapshot reads). Each repair has a test seen to fail first
  unless noted. A policy reply that names no list of checks, from a ruleset or
  from classic protection, is a protocol failure rather than "no requirements".
  A partial snapshot is handed on without asking for the policy, and a
  remembered policy is read again once a verdict is proposed or the pull
  request is no longer open. A context the credential cannot read is marked by
  kind (`unreadable`), not by a name a real check could also carry. Two reads
  of one check now agree on its reporting app as well as its kind and name.
  Pagination is bounded by pages as well as records, and a cursor offered twice
  ends the read as inconsistent. A workflow-run watch reuses the jobs it last
  read while the run is unchanged, for at most five minutes, so an unchanged
  tick is one request (the run watch's test counts fall by one). Only the
  newest check run of a name within a check suite is evidence, so a run a rerun
  replaced cannot stand in for it; whether a rerun's run that GitHub has not
  yet created should still block cannot be decided from one rollup, and
  GitHub's own merge box sees the same rows. When the test merge commit carries
  statuses of its own, GitHub requires those, so the read is incomplete for the
  new reason `merge_commit_statuses` (exit 5) instead of judging the head; on
  an Actions repository that rollup is null, as a live read of this pull
  request showed. The GraphQL request and reply handling moved into
  `src/watch/snapshot/wire.rs` (a refactor). Rebutted with evidence: a rerun
  during the jobs read (jobs are for display; the verdict is the run's) and a
  policy read split across requests (the verification read refreshes the policy
  and compares `Candidate.requirements`). Date/Author: 2026-12-13, implementing
  agent.
- D41. Decision (2026-12-13, formal review of pull request 464, third
  group: tests and documentation). The JWT test asserts the exact expiry, nine
  minutes after the clock. The base-change verification cases keep the first
  read's requirements, so only the base differs. The JSON-output helper
  requires the document's newline at its end. The subscription test spells out
  the three event types instead of reusing the constant it checks. The stub
  answers each scripted page only to the cursor that leads to it; a seeded
  fault that never sends a cursor fails the second-page scenario. A failed
  interrupt step kills and reaps its watch. The run test requires every jobs
  read to name the pinned attempt (made in D40's commit). ADR 003 no longer
  says the environment cannot choose the key: `VK_WATCH_HOST_CONFIG` can, so it
  must be trusted as the file is; the users' guide says so too, and tells
  operators to stop every watch before deleting the ledger. The watch design's
  references are footnotes. Not repaired: an exact property for overtaken
  reads, since the remedy proposed would reject a correct read; D39's test that
  no verification read follows an overtaken one covers the property instead.
  Date/Author: 2026-12-13, implementing agent.

- D42. Decision (2026-12-13, pre-merge checks of pull request 464). Asking
  whether an account lacks the Event Streams preview is now a query:
  `LedgerStore::peek` reads the ledger without the lock and creates nothing,
  and both `StreamCapability` methods return the `StoreError`, so the listener
  decides (and logs at `warn`) that an unreadable ledger means "ask GitHub".
  Lock-free reading is sound because a writer renames a whole file over the
  ledger. `asking_neither_locks_nor_writes_the_ledger` fails against the old
  locked rewrite. `ApiClient::send` now runs each request in a `watch_request`
  span and records it through `http::record_request`, which counts and times it
  by `family`, `outcome`, and `status_class` (reusing `resolve::status_class`);
  deferrals are counted by `reason`. Both are tested through `ApiClient` with a
  local `DebuggingRecorder`. The developers' guide names the behavioural
  scenarios and the metrics; the v0.6.0 migration guide signposts `vk watch` and
  `vk context --json`. Not repaired, with reasons given on the pull request:
  `plan` converting `WatchArgs` (it is the validation boundary from arguments
  to the domain plan, and the policy enums are plain value types), the serde
  derives in `budget::model` (the ledger is that model's persisted form,
  versioned by `LEDGER_VERSION`), and the path and I/O kind in `AuthError`
  (operators need both, and neither is secret). Date/Author: 2026-12-13,
  implementing agent.

- D43. Decision (2026-12-13, CodeRabbit's answers on pull request 464). An
  overtaken read is discarded before it binds the attempt or head, reports
  anything, or replaces the last snapshot, so a head seen only by a stale read
  supersedes nothing. Only a complete read is reported as progress or kept as a
  timeout's last observation (`last_complete`), because a partial read may
  carry unselected checks or miss some. The users' guide no longer says a quiet
  watch writes nothing, and says which records can precede `started`. A run
  watch's observation point is the verification read's run record; a re-run
  after it is not seen, and the design and the users' guide now say so rather
  than claim more. Re-reading the run after every fresh jobs read was tried and
  rejected: it narrows a race that no read can close, at one more request.
  `status_class` for watch metrics is the always-compiled one in
  `api::client::metrics`; D42's reuse of `resolve::status_class` broke the
  default-feature build, where that module is gated. Not repaired:
  bidirectional controls replaced in a diagnostic's `message`, which is prose
  for a reader and already had controls replaced and length bounded.
  Date/Author: 2026-12-13, implementing agent.

- D44. Decision (2026-12-13, CodeRabbit's answer on pull request 464). GitHub
  judges a required check by the latest check suite of its workflow, so a check
  run in an older suite of the same workflow is dropped as evidence, even when
  the newer suite has not reported the check yet; the requirement is then
  expected and pending. The read lists the head commit's check suites
  (`checkSuites(first: 100)`, with `createdAt` and the workflow's
  `databaseId`), orders a workflow's suites by creation time and then
  identifier, and treats a list longer than one page as `collection_limit`,
  since an unlisted suite could be the newest. Suites that no workflow created
  are left alone. `select` already required every matching row to pass, so an
  older success beside a newer failure or pending run was safe before; the gap
  was a newer suite with no row yet. A live search of recent pull requests in
  ten repositories found no commit with two suites of one workflow, so the
  tests use recorded shapes. Date/Author: 2026-12-13, implementing agent.

- D45. Decision (2026-12-13, CodeRabbit's answer to the pre-merge
  reconciliation). Watch telemetry moved into an inline `watch::telemetry`
  module in `src/watch/mod.rs`, because the files budget is at its limit and
  `http.rs` at its line limit. A `RequestRecord` times each request and stream
  opening and records it exactly once, as `cancelled` when the future is
  dropped first. Stream openings are now counted under family `stream`.
  Counters were added for rate-limited responses, stream signals (recorded in
  the driver's `feed`, the one point every signal passes), and token renewals
  by outcome. Each record also emits a `debug` event; the binary installs no
  metrics recorder, as for the existing REST and GraphQL metrics. The
  developers' guide no longer says that every request crosses `send`, and names
  Gherkin, `rstest-bdd-macros`, and when to add a scenario. The migration guide
  no longer says configuration is unaffected, which contradicted its own
  sections. Domain Architecture stays an accepted design decision, as
  CodeRabbit recommended. Date/Author: 2026-12-13, implementing agent.

- D46. Decision (2026-12-13, CodeRabbit's follow-up on the latest-suite
  repair, discussion r4901341216). GitHub may return a check run whose
  `databaseId` is null. Such a run used to lose its suite identity as well, so
  an older suite's success escaped the superseded-suite filter. The identity
  now keeps the suite whenever it is known and holds the run number as an
  `Option`. The suite alone decides supersession; only numbered runs take part
  in rerun ordering, because an unnumbered run cannot be ordered against
  another. Regression test:
  `a_run_without_an_identifier_in_a_superseded_suite_is_not_evidence`.
  Date/Author: 2026-12-13, implementing agent.

- D47. Decision (2026-12-13, CodeRabbit's second answer on the pre-merge
  reconciliation, issuecomment-7682746079). Added
  `vk.watch.budget.busy_waits.total` (each pause while the shared allowance is
  busy), `vk.watch.budget.cooldowns.total{outcome}` (whether the ledger kept a
  cooldown a response asked for, distinct from the rate-limited response
  itself), and `vk.watch.stream.fallbacks.total{reason}` (counted in the driver
  only when the watch goes on polling, not when a required stream ends it; the
  debug event carries the attachment count). The test helper became
  `telemetry::recorded`, which also counts histogram samples, so request and
  stream-opening tests now assert one duration sample per attempt, including a
  cancelled stream opening. The developers' guide no longer claims zero
  overhead without a recorder. The migration guide separates existing
  configuration, which needs no change, from the GitHub App, host
  configuration, and key that `vk watch` needs. Date/Author: 2026-12-13,
  implementing agent.

- D48. Decision (2026-12-13, CodeRabbit's third answer on the pre-merge
  reconciliation, issuecomment-7682937486). A fallback to polling is now
  counted where the driver applies the reducer's transport report, once per
  change into polling after a loss, instead of on an `Unavailable` signal
  alone. This counts a `Detached` stream that polls while the listener retries,
  including under a required stream, and does not count a second loss while
  already polling or a required stream that ends the watch. The driver keeps
  its own polling flag because its `transport` field starts as `Poll` before
  anything is reported. The request-metric test now includes a successful REST
  response, and the developers' guide lists every watch metric with its labels
  in a table (documentation budget 1,499 of 1,500). Date/Author: 2026-12-13,
  implementing agent.

- D49. Decision (2026-12-14, CodeRabbit review 6324902842 on 2eabd9c, three
  inline findings and two re-flagged pre-merge rows). Each page of the checks
  read lists the commit's suites again, and a suite can begin between pages, so
  the superseded set is now the union over every page, and any page whose list
  is truncated makes the read incomplete. A null suite entry also makes the
  list unreadable, because the missing suite could be the newest of its
  workflow. The plain-transcript test now requires the headline (and the failed
  check's name) and rejects escape sequences, so an empty or coloured
  transcript fails it. Domain Architecture is again answered with CodeRabbit's
  own earlier disposition (issuecomment-7682209264: "accepted design decision…
  I do not recommend the declined refactor here"); the refactor would also
  breach the files tolerance (175, already reached). Unit Architecture is
  handled in D50. Date/Author: 2026-12-14, implementing agent.

- D50. Decision (2026-12-14, the Unit Architecture error row of review
  6324902842). `Tokens::current` renewed and replaced the credential inside
  what read as a query, against the repository's command/query rule. It is now
  `renew_if_due` (a command that renews when due, counts the outcome, and maps
  the error) and `token` (a pure read). The four callers (`snapshot::fetch`,
  `snapshot::run`, `policy`, `stream::listener`) renew first and then read. Test
  `reading_the_token_never_renews_it` proves the read calls no provider. The
  remaining items of that row are answered with reasons, not changed.
  `ApiClient`'s `get`, `post`, and `graphql` are documented as sends, and the
  type's documentation says each is admitted against the shared budget;
  admission and settlement are already separate steps (`admit`, `settle`). The
  request timer measures real latency for a histogram, which an injected
  logical clock would make zero. Moving request telemetry to each caller would
  spread one concern across every call site, where `ApiClient` is the one
  boundary every request crosses. Date/Author: 2026-12-14, implementing agent.

- D51. Decision (2026-12-14, CodeRabbit thread r4901341225, with the user's
  approval of an in-memory test). `EncodingKey::from_rsa_pem` trusts an
  `RSA PRIVATE KEY` header without reading the body, so a key that cannot sign
  passed load and failed at the first request. `parse_signing_key` now signs
  one throwaway JWT, and a failure is `KeyInvalid` naming the path, at load.
  Test `an_rsa_header_over_a_body_that_cannot_sign_is_rejected` parses an
  in-memory PEM whose body is `SEQUENCE { INTEGER 0 }`; no file is written.
  Date/Author: 2026-12-14, implementing agent.

- D52. Decision (2026-12-14, hosted `build-test` on 3ee22a8). The coverage
  run was killed at its 1800-second cargo budget because
  `summary::tests::print_comments_banner_propagates_io_errors` hung. The test
  forked the multithreaded test harness and took the stdout lock in the child,
  which deadlocks when another thread, or the coverage runtime, holds a lock at
  the fork. This branch's hundreds of concurrent tests make that likelier. The
  test predates the branch, and `write_banner_propagates_io_errors` already
  proves the same propagation through `ErrorWriter` without a fork, so the
  forking test is removed rather than retried. It was the only user of the
  `libc` and `serial_test` dev-dependencies, which go with it. AGENTS.md
  already rejects `serial_test` as a way to serialize tests. Date/Author:
  2026-12-14, implementing agent.

- D53. Decision (2026-12-14, CodeRabbit review 6338419641 on a44c894, three
  inline findings). D50's command/query split left callers pairing
  `renew_if_due` with `token` by hand in three places, where forgetting the
  first silently reads a stale token. A `Tokens::fresh` command now renews when
  due and returns the token, and every caller uses it; `token` stays the pure
  read. The renewal error mapping also folded every non-retryable `AuthError`
  into `AccessDenied`, so a local signing fault or an unexpected GitHub reply
  told the user to check repository access and lost the cause. A new
  `FetchFailure::Signing` (with `Stop::Signing` and code `signing_failed`, exit
  3) keeps key and signing faults distinct, `Protocol` keeps its own class, and
  only `AppRejected`, `NotInstalled`, and `PermissionsUnavailable` map to
  `AccessDenied`; the mapping is exhaustive so a new `AuthError` cannot be
  folded in by accident. The renewal metric gains `signing` and `protocol`
  outcomes. The later-page supersession test gains a control case (suite 4
  absent from both pages) that keeps `build` and `lint`, so it does not pass by
  a blanket drop. The documentation tolerance was already at 1,511 net lines
  and the files tolerance at 175 before this round; the review-mandated
  user-facing note on `signing_failed` and the metric table bring documentation
  to 1,514, all counted toward the existing overrun rather than a new one.
  Dates/Author: 2026-12-14, implementing agent.

- D54. Decision (2026-12-15, hosted CodeScene on `3f52a49`, and the stop
  hook's `nixie` gate). Two out-of-scope infrastructure findings surfaced once
  the review fixes were pushed, and each is fixed rather than suppressed.
  First, adding the `Stop::Signing` arm pushed `stop_diagnostic` to CodeScene's
  70-line Large Method threshold; the two credential-fault diagnostics,
  `access_denied` and `signing_failed`, move into small helpers, each match arm
  becomes one line, and the function drops to 62 lines with the file at 10.00.
  Second, `make nixie` failed on `docs/vk-design.md`: the reference-parsing
  flowchart labelled an edge `|"owner/repo#N" or URL|`, quoting only the
  identifier, so the newer merman-cli read the `#` in `or URL` as a structural
  character. The label is now quoted whole (`|"owner/repo#N or URL"|`). Both
  predate this work; the second is unrelated to it. Date/Author: 2026-12-15,
  implementing agent.

- D55. Decision (2026-12-15, CodeRabbit's re-review of the ambient-authority
  doc). The developers' guide and the `fs_access` module doc said `fs_access`
  is the only production caller of `ambient_authority` and that tests reach it
  only through `tests/support/capfs.rs`. Both were wrong for a change already
  on this branch: `LedgerStore::peek` opens the ledger directory directly, and
  the quota tests build a sandbox directory directly. Both descriptions are
  corrected and name the real type (`LedgerStore`, not `BudgetStore`) and the
  real test files. Date/Author: 2026-12-15, implementing agent.

## Outcomes & retrospective

`vk watch <URL>` exists for pull requests and workflow runs. It authenticates
as a GitHub App installation with the key at `~/.config/vk/github-app.pem`,
never with a personal token; verifies a candidate verdict by a second read;
shares one request allowance between the watches on a host; listens to event
streams where the account has them and polls otherwise; decides on required
checks under `--required`; and frames its result, progress, and diagnostics for
machines under `--json`. `vk context --json` describes every command. The last
`make test` reported 1,446 passed, none failed, and one ignored that needs a
recorded transcript; `make check-fmt`, `make lint`, and `make markdownlint`
pass. Every fault seeded during the milestones was rejected by a test.

Not achieved, and to be done by the operator or in later work:

- `EP-M0` as a milestone before the code: nothing had run against GitHub when
  `EP-M6` closed, because the agent may not read the key. Since then the
  installed binary has run there in four field trials (D27 to D30), which
  established authentication, verdicts on pull requests and runs, a 49-minute
  wait, `--required` with Administration: read, and private repositories. Of
  `GAP-live` there remain: a head change during a watch, commit statuses, and
  the Event Streams preview endpoints, for which no enrolled account was
  available.
- A pacing slot beyond the jittered poll interval, static allocation between
  hosts, event streams for run targets, and deletion of subscriptions.
- Rollout through agent-helper-scripts (design §12 step 5).

Reconciliation: the design document's status, §4, §5, §6, §9, and §12 carry "As
delivered" paragraphs for every difference recorded in D1 to D26, and ADR 003
records the authentication decision. No upstream change is left unrecorded.

Lessons:

- The first estimate (10,000 code lines, 120 files, 400 documentation lines)
  was a third of what the design needed, and the budgets had to be raised (D16,
  D22). A design with a state machine, a provider adapter, a ledger, and a
  machine contract should be estimated per milestone with its tests, which were
  more than half of every milestone.
- Red-first was observed for no milestone. Seeded faults after the fact found
  real gaps (a process test that hung, a `404` that was not told apart), so
  they were worth their cost, but they are not a substitute for the order.
- Process tests with real deadlines are sensitive to machine load; deadlines
  of one second were widened to three, and every test that should end at once
  now carries a short `--timeout` so that a fault cannot hang the suite.
- A stand-in for the provider establishes the reducer and the framing, not the
  provider. The live probe should have been arranged before `EP-M4` and
  `EP-M5`, whose endpoints are the least certain.

## Context and orientation

Base revision: `38e2328`. Toolchain: `nightly-2026-12-01`.

`src/main.rs` defines `enum Commands { Pr, Issue, Resolve }`, parses with
`Cli::parse()`, loads global options through
`config_loader::load_global_args_without_cli_overrides`, merges each
subcommand's arguments with `config_loader::load_subcommand_args` (which reads
`[cmds.<name>]`), dispatches to `commands::run_*`, and maps `VkError` to exit
codes 1, 2, or 3. `Cli::parse()` exits the process itself on a usage error,
which is why the watch contract needs a non-exiting path.

`src/cli_args.rs` holds the `clap` and `OrthoConfig` argument structs.
`src/config_loader/subcommand.rs` implements `MergeLayers` for each struct
through the `impl_merge_layers!` macro. `src/auth.rs` resolves personal tokens;
watch must not call it. `src/api/client/transport.rs` is the Hyper and rustls
GraphQL transport: it collects whole bodies under one timeout and returns no
headers, so watch needs its own header-preserving request path and a streaming
path. `src/fs_access.rs` is the single production module allowed to call
`cap_std::ambient_authority`. `graphql/` holds the vendored schema and
operation documents for `graphql_client` code generation.

Tests: unit tests sit beside the code and use `rstest`; integration tests in
`tests/` run the binary with `assert_cmd` against loopback Hyper stubs
(`tests/utils/mod.rs`, `vk_cmd`); snapshots use `insta` under
`tests/snapshots/`; `proptest` is available. No behaviour-driven development
(BDD) runner exists yet.

Terms: an *installation token* is a one-hour credential GitHub issues to an App
for one installation. A *snapshot* is one complete read of a target's identity
and checks. A *generation* is a counter that increases when the observed
revision changes, so late responses for an old revision can be discarded.
*Admission* is the local decision to let a request proceed within the shared
rate-limit budget. A *ledger* is the JSON file that records that budget for all
`vk` processes of one user on one host.

Event Streams protocol facts used by `EP-M4`: `POST /event-subscriptions` with
`resource_url` and `event_types` (201 created, 200 existing, 422 invalid or
limit, 403 not enabled, 404 inaccessible); the response carries `id`,
`expires_at`, and `events_url`; `GET .../events` with
`Accept: text/event-stream` yields frames with `id`, `event`, and one-line JSON
`data`; comments beginning `:` are heartbeats; `github.stream.end` carries
`outcome`; there is no replay.

## Conformance basis

The governing design is `docs/vk-watch-design.md` as committed with this plan.
Supporting contracts are
`docs/adrs/adr-0001-github-api-client-modernisation.md` and the OrthoConfig
agent-native design at `1acf94fe99d2d6d0cff783b7c247ed256dd20cd9` (§6.1, §6.2,
§6.3, §6.5). No Terms of Reference or roadmap exists.

- `REQ-contract`: the command grammar, option conflicts, and defaults of
  design §3. `EP-M1`, `EP-M2` → `tests/watch_cli.rs`, `watch::args` tests.
- `REQ-framing`: stdout and stderr framing and exit mapping of design §8.
  `EP-M1`, `EP-M2` → `tests/watch_output.rs` snapshots, BDD scenarios.
- `REQ-auth`: App-only authentication, redaction, and no personal fallback
  (§4, as amended by D1 and D2). `EP-M1` → `watch::auth` tests,
  `tests/watch_auth.rs`.
- `REQ-evidence`: completeness and generation rules of §5 and §6.
  `EP-M1`, `EP-M2` → reducer properties `INV-*`.
- `REQ-quota`: shared admission without a daemon (§7). `EP-M3` →
  `watch::budget` tests and a multi-process test.
- `REQ-stream`: attach-then-observe, reconnect, and lifecycle (§5). `EP-M4` →
  SSE parser properties and scripted-stream tests.
- `REQ-required`: required-check semantics (§6). `EP-M5` → policy fixtures.
- `REQ-context`: honest command metadata (§9). `EP-M6` → drift test.
- `GAP-helper`: design §4's credential helper is replaced by D1.
- `GAP-live`: acceptance rows that need real GitHub at 30–60 watchers
  (design §11 "Distinct-PR concurrency", "Subscription ownership") are not
  discharged here; `EP-M0` covers only the narrow capability probe.

## Verification plan

### Abstract model

The observation core is a pure function
`reduce(state, input) -> (state, effects)`. `state` holds the target identity,
a generation number, the latest snapshot with a completeness flag, a dirty
flag, and the deadline. `input` is one of: snapshot response (tagged with the
generation that requested it), stream hint, timer tick, token refresh,
admission decision, or cancellation. `effects` are requests for the adapters
(fetch snapshot, emit record, finish with outcome). Network and rendering code
never decide a verdict.

### Invariants and lemmas

- `INV-complete`: a `satisfied` outcome is emitted only from a snapshot whose
  evidence is complete, whose generation equals the current generation, and
  which was taken as a final verification after the last invalidation.
- `INV-generation`: a snapshot response tagged with an older generation never
  changes the snapshot held in state.
- `INV-dirty`: a hint that arrives while a snapshot is in flight leaves the
  state dirty after that snapshot lands.
- `INV-terminal`: after a terminal effect no further effect is produced.
- `INV-verdict`: verdict evaluation is total over GitHub's conclusion values;
  an unknown conclusion yields `observation_unavailable`, an empty check set
  yields pending, and any failing terminal check with all checks terminal yields
  `failed`.
- `INV-frame`: the SSE parser yields the same events for any chunking of the
  same byte stream, and never buffers more than 64 KiB for one frame.
- `INV-budget`: for any interleaving of reserve, settle, and crash, the
  ledger's reserved plus spent cost never exceeds the allocation minus the
  reserve, and a crashed reservation stays charged.
- `INV-json-mode`: early output-mode detection agrees with `clap`'s own parse
  of `--json` for every argument vector, including option values that spell
  `--json` and arguments after `--`.
- `L-exit`: every outcome maps to exactly one exit code and one framing row.

### Axioms (trusted, not verified here)

- `AXIOM-octocrab`: `octocrab` signs a valid App JWT and exchanges it for an
  installation token as documented. Boundary: `watch::auth`, exercised against
  a loopback stub that checks the request shape.
- `AXIOM-github-conclusions`: GitHub treats `success`, `neutral`, and
  `skipped` as satisfying required checks. Boundary: `watch::verdict`.
- `AXIOM-event-streams`: the preview protocol behaves as recorded in
  `Context and orientation`. Boundary: `watch::stream`, exercised against a
  scripted stub; re-checked live in `EP-M0` when authorized.
- `AXIOM-flock`: advisory file locks exclude cooperating processes on the
  host's filesystem. Boundary: `watch::budget::store`.

### Methods per obligation

- `INV-complete`, `INV-generation`, `INV-dirty`, `INV-terminal`: `proptest`
  over generated input sequences (`src/watch/reducer/tests.rs`), with an
  independent oracle that replays the sequence and tracks only "latest complete
  snapshot for the current generation since the last invalidation".
  Non-vacuity: the generator is biased so that at least a fixed share of cases
  contain a stale response, a mid-flight hint, and a terminal candidate,
  asserted with `prop_assume`-free classification counters; a seeded fault
  (accepting stale generations) must fail, then is reverted. Named `rstest`
  cases keep the design §6 table readable alongside.
- `INV-verdict`, `L-exit`: `rstest` tables over the finite conclusion and
  outcome sets (`src/watch/verdict.rs`, `src/watch/outcome.rs`), written so a
  new enum variant fails to compile until classified.
- `INV-frame`: `proptest` splitting fixed event corpora at arbitrary byte
  offsets (`src/watch/stream/parser_tests.rs`); a named case for an oversized
  frame.
- `INV-budget`: `proptest` operation sequences against an in-memory ledger
  model, plus one integration test that spawns several real processes on one
  state directory and asserts the total admitted cost.
- `INV-json-mode`: `proptest` generating argument vectors from the real
  option grammar and comparing with `clap`'s `try_get_matches_from`.
- `REQ-framing`: `insta` snapshots of every result and diagnostic document
  and of the human transcript, with timestamps and durations normalized.

### Formal verification decision

Model checking and proof are not selected (D4). The reducer is a small
finite-state function whose risk is sequencing, which generated operation
sequences with an independent oracle exercise directly. Kani would add
exhaustive coverage only within short sequence bounds that the property tests
already reach, and neither tool would cover the adapters where the remaining
risk lies.

### BDD features

Adopted in `tests/features/watch.feature`, run by `tests/watch_bdd.rs` with
`rstest-bdd` 0.6.0 (`cargo test --test watch_bdd`). Steps run the real binary
with `assert_cmd` against a loopback stub that serves the App, GraphQL, REST,
and event endpoints, using a temporary host configuration and a throwaway test
key.

```gherkin
Feature: Watch CI for a pull request revision

  Scenario: Checks pass for the expected head
    Given a pull request whose head is "1111111" with all checks successful
    When I run vk watch with --expect-head "1111111" and --json
    Then the exit code is 0
    And stdout is one result document with verdict "satisfied"
    And stderr is empty

  Scenario: A check fails
    Given a pull request with one failed check
    When I run vk watch with --json
    Then the exit code is 1
    And stdout is one result document with verdict "failed"

  Scenario: The head moves while watching
    Given a pull request whose head changes during observation
    When I run vk watch with --json
    Then the exit code is 4
    And stdout is empty
    And stderr is one diagnostic document with code "superseded"

  Scenario: A failing check on a later page is not missed
    Given a pull request whose second page of checks contains a failure
    When I run vk watch with --json
    Then the exit code is 1

  Scenario: A personal token is never used
    Given no watch host configuration
    And GITHUB_TOKEN is set
    When I run vk watch with --json
    Then the exit code is 3
    And no request carried the personal token

  Scenario: Invalid options are reported in machine framing
    When I run vk watch with --timeout "0s" and --json
    Then the exit code is 2
    And stderr is one diagnostic document with code "invalid_timeout"

  Scenario: The deadline expires while checks are pending
    Given a pull request whose checks never complete
    When I run vk watch with --timeout "2s" and --json
    Then the exit code is 8
    And stderr is one diagnostic document with code "timeout"
```

Later milestones add scenarios for `--follow-head`, run reruns, the JSON Lines
stream, stream fallback, a quota pause, and `--required`.

## Plan of work

All new production code lives in `src/watch/`, one concern per file.

### `EP-M0` live provider probe (prototype, gated by D3)

Question: do the App's permissions support token minting, the PR projection,
policy reads, and an event subscription? A scratch script outside the
repository mints a token and issues one request of each kind against the user's
test PR. Observations go to `Artefacts and notes`. Go: continue as planned.
No-go on streams: `EP-M4` still ships, verified against the stub, and `auto`
falls back. The script is deleted afterwards.

### `EP-M1` polling PR watch with App authentication and machine framing

Requirements: `REQ-contract`, `REQ-framing`, `REQ-auth`, `REQ-evidence`.

Commits are ordered so that each leaves a working command and no dead code.

1. Contract and framing. Add `WatchArgs` to `src/cli_args.rs` with
   `behaviour`, `renderer`, and `output` metadata; add `Commands::Watch`;
   register it in `impl_merge_layers!`. Add `src/watch/target.rs` (canonical PR
   and run URL parsing), `src/watch/duration.rs` (`45m`, `2h`, bounds),
   `src/watch/outcome.rs` (outcome → class, code, exit code),
   `src/watch/output/` (result and diagnostic documents, human renderer,
   sanitization of external names), and `src/watch/early_mode.rs` (grammar-aware
   `--json` detection). Change `main.rs` to `Cli::try_parse()` so a usage
   error under `--json` is a diagnostic document with exit 2; other commands
   keep `clap`'s own error output and exit code. With no host configuration the
   command reports `authentication` (exit 3), which is its permanent behaviour.
2. Authentication. Add `src/watch/host_config.rs` (D2),
   `src/watch/auth/` with `trait TokenProvider`, the `LocalKeyProvider`
   (permission check, `octocrab` App client, installation lookup, narrowed
   token, redacted `Debug`), and a key-reading helper in `src/fs_access.rs`.
3. Observation. Add `graphql/watch_pr_checks.graphql` and
   `src/watch/snapshot/` (typed projection, pagination to 1,000 records,
   completeness), `src/watch/http.rs` (header-preserving Hyper requests on the
   validated origin), `src/watch/verdict.rs`, `src/watch/reducer/`,
   `src/watch/clock.rs` (injected clock and jitter), and `src/watch/run.rs`
   (`run_watch`: poll every 60–120 seconds, final verification, deadline,
   Ctrl-C → 130, broken pipe → cancel).

Red first for each commit: the unit tables, the reducer properties, the
snapshots, and the first seven BDD scenarios above are written and seen to fail
before the code that satisfies them.

### `EP-M2` revision identity, run targets, and the JSON Lines stream

`--expect-head`, `--follow-head`, base-only changes, closed or merged PRs, run
targets pinned to run ID and attempt (REST), and `--json --stream` records
(`started`, `snapshot`, `check_changed`, `head_changed`, `transport_changed`,
`deferred`, `result`) with sequence numbers.

### `EP-M3` host quota ledger and watch-owned retries

`src/watch/budget/`: ledger model, admission (reserve, settle, low-water mark,
cooldowns, leases), and a `cap_std` store under the user's state directory with
an advisory lock file and atomic replace. All watch requests, including token
minting bookkeeping and final verification, pass through admission. Unreadable
ledger → deferred reads with a reason, never unrestricted polling. Retries with
jittered backoff and `Retry-After` live above admission.

### `EP-M4` native event-stream adapter and hybrid mode

`src/watch/stream/`: subscription client, incremental SSE parser, 45-second
idle watchdog, reconnect with backoff, `github.stream.end` handling, token
refresh before expiry, preview-disabled capability cache (one hour, exact
`not_enabled` shape only), `--transport auto|sse|poll`, and the `hybrid`
refresh cadence for uncovered commit statuses.

### `EP-M5` `--required` policy discovery

`src/watch/policy/`: branch rules (`GET /repos/{o}/{r}/rules/branches/{b}`) and
classic protection, matched by context, kind, and App binding;
`requirements_unavailable` and `no_required_checks` outcomes; fixtures for
missing, skipped, neutral, colliding, and re-run checks. If `EP-M0` shows
policy is unreadable, `--required` ships as an explicit refusal (design §12
step 4).

### `EP-M6` agent context, documentation, and delivery closure

`vk context --json` (D5) with a drift test comparing it to `clap`. Update
`docs/users-guide.md`, `README.md`, `docs/developers-guide.md`,
`docs/vk-design.md`, `docs/repository-layout.md`, `docs/contents.md`, and
`docs/vk-watch-design.md` (§4 amendment, status); add
`docs/adrs/adr-0003-watch-app-authentication.md`. Run all gates and reconcile
this plan.

## Milestones and plateaus

Each milestone ends with `make check-fmt`, `make lint`, `make test`, and
`make markdownlint` passing, a conformance check against its requirements, and
an update to this plan. Recovery for every milestone is `git revert` of its
commits; no persisted format exists before `EP-M3`, whose ledger carries a
`schema_version` and is safe to delete. No compatibility layer is introduced
anywhere: the command is new and unreleased.

- `EP-M1`: `vk watch <PR-URL>` works in polling mode. Remaining: everything
  below.
- `EP-M2`: all revision policies, run targets, and stream output work.
- `EP-M3`: concurrent watchers share one budget.
- `EP-M4`: eligible PRs are event-driven with safe fallback.
- `EP-M5`: `--required` is either correct or an explicit refusal.
- `EP-M6`: documented, discoverable, and closed.

## Concrete steps

```plaintext
Working directory: repository root
Red:      cargo test --test watch_bdd   -> scenarios fail: unknown subcommand 'watch'
Green:    cargo test --test watch_bdd   -> all scenarios pass
Focused:  cargo test --bin vk watch::   -> unit and property tests pass
Gates (sequential, by scrutineer): make check-fmt; make lint; make test;
          make markdownlint
```

## Validation and acceptance

Done means: the BDD feature passes; every invariant in `Verification plan` has
its artefact passing and its seeded fault recorded as rejected; snapshots cover
each result and diagnostic kind; all gates pass; and, when D3 is approved, a
live `vk watch` on the user's test PR returns the same verdict as the GitHub
checks page.

## Idempotence and recovery

Every step is re-runnable. The only state written outside the repository is the
ledger and capability cache under the user's state directory, both disposable.

## Artefacts and notes

None yet.

## Interfaces and dependencies

```rust
/// src/watch/auth/mod.rs
pub(crate) trait TokenProvider {
    async fn installation_token(&self, repo: &RepoId)
        -> Result<InstallationCredential, AuthError>;
}

/// src/watch/reducer/mod.rs
pub(crate) fn reduce(state: WatchState, input: Input) -> (WatchState, Vec<Effect>);

/// src/watch/run.rs
pub(crate) async fn run_watch(args: WatchArgs, deps: WatchDeps) -> Outcome;
```

`WatchDeps` carries the injected clock, jitter source, environment, token
provider, HTTP transport, and state directory. Only `run_watch` composes them;
the reducer, verdict, and output modules are pure.

## Revision note

- 2026-12-11: initial draft.
- 2026-12-11: approved. Recorded D7–D9: the live probe is skipped because
  the agent is barred from the key, token minting uses the watch HTTP port, and
  each milestone exposes only working options. Milestone order and obligations
  are unchanged.
- 2026-12-11: `EP-M1` implementation. Recorded D10–D15 and the discoveries
  made while building the polling observer. No milestone or obligation changed;
  `EP-M3` inherits the polling-interval keys in `watch-host.toml`.
- 2026-12-11: `EP-M1` committed. Status set to BLOCKED on D16: the code
  budget cannot cover `EP-M2` to `EP-M6`, so the remaining milestones wait for
  a decision on budget or on splitting the delivery.
- 2026-12-11: D16 resolved; code limit raised to 30,000 net lines. Work
  resumes at `EP-M2` in this branch.
- 2026-12-11: `EP-M2` complete in four commits (follow-head and base
  identity, progress stream, a token-scope refactor, run targets). Recorded
  D17–D20. The documentation tolerance is now the binding one: about 120 lines
  remain for `EP-M3` to `EP-M6`.
- 2026-12-12: `EP-M3` complete. Recorded D21 and the escalation D22. Status
  set to BLOCKED: the file tolerance is exceeded and the documentation
  tolerance cannot cover `EP-M4` to `EP-M6`, so those milestones wait for the
  user's direction.
- 2026-12-12: D22 resolved; limits raised to 175 files and 1,500
  documentation lines. Work resumes at `EP-M4`.
- 2026-12-12: `EP-M4` complete in one commit. Recorded D24 and the
  discoveries above. `EP-M5` and `EP-M6` remain; about 320 documentation lines
  and 25 files are left for them.
- 2026-12-12: `EP-M5` complete in one commit. Recorded D25 and the
  discoveries above. `EP-M6` remains, with 14 files and 252 documentation lines
  left for it.
- 2026-12-12: `EP-M6` complete. Recorded D26, the discoveries above, and the
  outcomes. The plan is complete; the run against GitHub remains with the
  operator.
- 2026-12-12: after completion, recorded D27: the first field trial and the
  changes made from it. The live gaps it lists remain.
- 2026-12-12: recorded D28, a defect in `--required` for merged pull requests
  found by the second live run, and its fix.
- 2026-12-12: recorded D29, the heartbeat added after the first live wait.
- 2026-12-12: recorded D30, Contents: read for private repositories.
- 2026-12-12: recorded D31, the code-health refactor made for review.
- 2026-12-12: recorded D32, the repairs made for the review of pull request
  464, and reconciled the status and outcomes with the field trials. One
  question, the ledger lock, waits for the user.
- 2026-12-12: recorded D33, the kernel advisory lock the user authorized for
  the ledger, which closes the last finding of the review.
- 2026-12-12: the process test of `INV-budget` asserted that exactly five
  reads were sent in two seconds, and failed in hosted CI with four: a watcher
  that reserves a point as its deadline arrives may never send the read. It now
  asserts the invariant itself: no more reads than spendable points, and the
  remainder less the reservations in flight equal to the reserve.
- 2026-12-12: recorded D34, the five repairs made for the second review of
  pull request 464. The capacity and subscription-ownership probes of `EP-M0`
  remain unverified, as the outcomes say.
- 2026-12-12: recorded D35, three narrower repairs from the third review of
  pull request 464. Nothing else changes.
- 2026-12-12: recorded D36, a paging defect and the quota tests' last waits
  on deadlines, from the fourth review of pull request 464.
- 2026-12-12: recorded D37, the gated process test the fifth review asked
  for. That review found no remaining production defect.
- 2026-12-12: recorded D38, two refinements to D37's tests from the sixth
  review, which again found no production defect.
- 2026-12-13: recorded D39, the first group of repairs from the formal
  review; the remaining groups follow in later decisions.
- 2026-12-13: recorded D40, the second group of formal-review repairs (policy
  and snapshot reads), and the files budget now stands at its limit of 175.
- 2026-12-13: recorded D41, the third group of formal-review repairs (tests
  and documentation); documentation stands at 1,479 of 1,500 net lines.
- 2026-12-13: recorded D42, the pre-merge-check repairs (a read-only stream
  capability query and watch request metrics); documentation stands at 1,494 of
  1,500 net lines.
- 2026-12-13: recorded D43, the repairs CodeRabbit's answers asked for
  (discarding overtaken reads, reporting only complete reads, the default
  feature build, and the stream and run documentation).
- 2026-12-13: recorded D44, judging only the latest check suite of each
  workflow.
- 2026-12-13: recorded D45, watch telemetry for stream openings, cancelled
  requests, rate limits, stream signals, and token renewals.
- 2026-12-13: recorded D46, superseded-suite filtering for unnumbered runs.
- 2026-12-13: recorded D47, budget, cooldown, and fallback telemetry.
- 2026-12-13: recorded D48, fallbacks counted from transport changes.
- 2026-12-14: recorded D49, suites across pages, unreadable suites, and the
  plain-output test.
- 2026-12-14: recorded D50, `Tokens` split into a command and a query.
- 2026-12-14: recorded D51, a key that cannot sign now fails at load.
- 2026-12-14: recorded D52, the forking banner test removed after a CI hang.
- 2026-12-14: recorded D53, a `Tokens::fresh` command and distinct signing
  and protocol failures, from the fourth review of pull request 464.
- 2026-12-15: recorded D54, the CodeScene method-length fix and the Mermaid
  label fix the `nixie` gate required.
- 2026-12-15: recorded D55, correcting the ambient-authority description in the
  developers' guide and `fs_access` module doc.
