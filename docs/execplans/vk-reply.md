# Reply to a GitHub comment with a dedicated identity

## Purpose / big picture

An operator can preview or post one answer to a conversation comment or inline
review comment, then use its tracking ID to check an uncertain outcome without
blindly repeating the write. A verified result prints a public URL. A failure
reports whether the write happened, could have happened, or never happened.

## Conformance basis

Start at leynos/vk main revision `8c4c9223a05187fad434b9978ba9a276f24248ea`. The
[reply design](../vk-reply-design.md) sections 4–16 and 18–19 define the
contract, subject to the operator's 19 December 2026 exclusion of randomized
account selection. Revise proposed
[ADR 004](../adrs/adr-0004-reply-token-pool-identity.md) and the design
together. Preserve ADR 001's REST client choice where safe. There is no
matching roadmap task or assigned issue. The single implementation milestone M1
covers the entire amended contract.

## Context and orientation

Read [the layout](../repository-layout.md) and [the index](../contents.md).
From the repository root, inspect `src/main.rs` for dispatch, `src/cli_args/`
for command inputs, `src/ref_parser/` for references, and `src/agent_context/`
for machine discovery. Compare `src/cli_common/early_mode.rs`,
`src/watch/entry.rs`, `src/watch/host_config.rs` and `tests/watch_bdd.rs` for
early diagnostics, configuration isolation and behaviour tests. Reuse existing
facilities where they fit. The [watch plan](watch-subcommand.md) expanded
beyond 110 files and finished at 170 files and 24,270 code lines across several
milestones. Tests, fixtures and discovery count here even though reply has no
streaming or cache.

Use the pinned nightly and Makefile tools, the Rust router and hexagonal
architecture guidance, then PR creation and babysitting for delivery. Use
disposable private directories and loopback HTTP fixtures for tests. No real
credential is needed for local tests.

## Constraints

Use one required `[reply].github_token_file` in the checked default host
configuration. Reject lists, missing credentials, unverifiable identity and the
lifecycle account (the account managing the PR). Never substitute another
credential. Never send more than one POST, including redirects and retries.
Preserve the design's file, origin, time, input, pagination and secrecy bounds.
Keep domain decisions independent of infrastructure, files within 400 lines and
existing commands unchanged. Defer changes to skills and deprecation of
`resolve --message`. No live writes in tests.

## Tolerances (exception triggers)

Excluding ExecPlans, allow up to 100 code files and 14,000 changed code lines
for roughly 5,000 production and 6,000 test lines plus integration and fixture
contingency. Allow four configuration files and 1,500 changed configuration
lines for manifests and lock resolution. Allow 15 documentation files and 4,000
changed prose lines for the 1,652-line design, proposed ADR and guides
including reflow. Measure additions plus deletions with `git diff --numstat`
including staged new files against the base. Escalate before exceeding any
limit, changing the identity model, weakening verification, or introducing
another HTTP stack. No category borrows another's allowance.

## Risks

Redirects and hidden retries can duplicate a notification or disclose a
credential. Exercise production transport against two local origins. A timeout
after sending can hide a stored reply. Track dispatch independently of
decoding. Concurrent invocations can still race during duplicate checking.
Document this limitation. A live probe requires a designated scratch PR and
permission to notify its participants. Keep support status experimental until
that evidence exists.

## Plan of work

### M1. Deliver the command, verification and documentation

First add a binary test in `tests/reply_cli.rs` for invalid body input with
`--json` and no credentials. Run `cargo test --test reply_cli` and confirm the
missing command causes the failure. Add corresponding failing examples before
implementing each subsequent behaviour. Rerun focused tests after each change
and after cleanup.

Implement sections 4–6 in `src/ref_parser/` and `src/reply/`. Validate the
reference, explicit bounded body and optional UUID before credential access.
Compose from validated author and target fields, retaining the referenced
author while routing inline writes to the root. Use exactly one visible
tracking request or hidden marker.

For sections 7–12, define the reply use case and its narrow API port in
`src/reply/`. Inject time, UUID generation, identity lookup and the API. Keep
file access, the sanitized opt-in gh child and HTTP in adapters. Verify the
dedicated identity before target lookup. List the bounded discussion when a
tracking ID is supplied. Require an exact body and placement match, handle
collisions and incomplete scans, then issue at most one write and verify by
reading back. Apply the design's reconciliation rules to ambiguous writes. Keep
cancellation and cleanup inside the deadline.

Wire `ReplyArgs` and `Commands::Reply` before ordinary token loading. Render
one JSON document on the correct stream even on early errors. Describe the
write effect in `vk context`. Add safe tracing and metrics with recorder tests.
Update the design, ADR, index, layout, user, token and developer guides and
`docs/vk-design.md` per section 16.

## Verification plan

Use rstest tables for section 15's reference, body, author, identity, status
and placement cases. Use proptest for normalized text and marker uniqueness,
and insta for stable redacted framing across exit classes. Verify real loader
coexistence and precedence with injected environments and child processes.
Exercise 60,000 and 60,001 bytes, invalid permissions, hostile inherited
settings, redirects, incomplete lists, and cancellation before and after
dispatch. A successful fixture must record one POST and a verification GET. A
server that stores the body then disconnects must never see a second POST.
Wrong-root and wrong-body controls must fail verification. These observable
finite transitions require no formal proof or third-party implementation
assumptions beyond the documented API responses.

Implement the section 15 scenarios with rstest-bdd in `tests/reply_bdd.rs` and
`tests/features/reply.feature`, adapted to one identity. Examples for M1 follow.

```gherkin
Feature: Reply to one comment
  Scenario: Answer a nested comment
    Given a verified dedicated identity and a nested review comment
    When the operator replies
    Then one reply is posted to the root and verified by reading it back

  Scenario: Reject the lifecycle account
    Given the configured credential identifies the lifecycle account
    When the operator replies
    Then authentication fails before any write
```

Run `cargo test --test reply_cli` and `cargo test --test reply_bdd`, then
`make fmt`, inspect churn, and run `make check-fmt`, `make lint`, `make test`,
`make markdownlint`, `make nixie` and `git diff --check` sequentially. All must
pass. Inspect the complete diff and run focused CodeScene checks and the
base-to-head delta. Record results here or in the delivery ledger.

With an authorized scratch PR, record the status of a reply to a non-root ID,
the root ID returned for nested replies and available deleted, mannequin and
app author shapes. Record missing cases explicitly. Verify redirect isolation
locally. Never repeat a live write to diagnose an uncertain result.

## Delivery and recovery

Push each validated commit immediately, using the repository checkpoint marker
only before M1 completion. Open a draft against main. Verify hosted checks,
CodeScene and applicable assessments before readiness, then reconcile reviews
via the designated Rohga queue. Squash only at equilibrium with the verified
head and check integration separately. On failure retain evidence, repair and
rerun the affected checks. Revert the feature commit to withdraw the command. A
revert cannot retract an already published comment.

## Progress

- [x] 2026-12-19. Verified main and recorded the single-identity scope.
- [x] 2026-12-19. Operator approved M1 and the scratch probe.
- [x] 2026-12-19. Reproduced the missing JSON framing on an archived baseline.
- [x] 2026-12-19. Implemented M1 and recorded probe coverage. Formatting,
  lint, tests, Markdown and diagram validation passed locally. The PR retains
  hosted validation, assessment and merge evidence.

- [x] 2026-12-19. Addressed the five findings from the
  [draft assessment](https://github.com/leynos/vk/pull/473#issuecomment-7874461495)
  with tests for cancellation boundaries, reconciliation authors, timestamps,
  trace collection and the additional verification cases.

- [x] 2026-12-19. Addressed the
  [second assessment](https://github.com/leynos/vk/pull/473#issuecomment-7874965585).
  Bound preference loading, preserve known state on output or body failure and
  isolate certificate trust per
  [ADR 0005](../adrs/adr-0005-isolate-reply-transport.md).

- [x] 2026-12-19. The
  [third assessment](https://github.com/leynos/vk/pull/473#issuecomment-7875342217)
  identified blocked stdout and stalled preflight responses. A full socket and
  stalled 403 and 429 bodies reproduced all three failures before repair.

- [x] 2026-12-19. The
  [fourth assessment](https://github.com/leynos/vk/pull/473#issuecomment-7875613628)
  prompted bounded stderr delivery, partial output guidance, opt-in metrics
  collection and Unicode composition properties across both target kinds.

- [x] 2026-12-19. The
  [fifth assessment](https://github.com/leynos/vk/pull/473#issuecomment-7875948045)
  clarified the uniqueness property. A quoted UUID is ordinary text. Only
  generated tracking fields count towards the single-field invariant.

- [x] 2026-12-19. The
  [whole-plan assessment](https://github.com/leynos/vk/pull/473#issuecomment-7876171105)
  cleared M1. Pre-merge checks prompted an explicit reconciliation date,
  injected cancellation and lifecycle lookup, separation of CLI diagnostics
  from recovery policy, placement and path properties and a migration note.

- [x] 2026-12-19. The
  [formal review](https://github.com/leynos/vk/pull/473#pullrequestreview-6426915722)
  prompted one cancellation listener per invocation, explicit output adapters
  and checks for time overflow, redirects, paging, unreadable comment bodies,
  recovery URLs, stalled refusals and both forms of retry delay.

- [x] 2026-12-19. A further
  [assessment](https://github.com/leynos/vk/pull/473#issuecomment-7876657194)
  identified a missing human warning without tracing. The stage port now
  reports the coincidence independently. Pre-merge checks also prompted
  injected time sources, typed server times and distinct recovery signals.

- [x] 2026-12-19. All ten inline findings were confirmed resolved. The
  [next assessment](https://github.com/leynos/vk/pull/473#issuecomment-7876924890)
  showed that a blocked warning could consume the preview budget. Optional
  output now follows delivery and observes cancellation. Pre-merge checks
  prompted fallible checkout discovery and a service-owned recovery window.

- [x] (2026-12-20) Split host reads from lifecycle discovery and shared the
  invocation clock with process startup, result delivery and optional stderr.
  Added tests for suppressed effects and the remaining output budget.

- [x] (2026-12-20) Reproduced misleading branches in `FETCH_HEAD` and limited
  discovery to the remote. Checked grammar-error framing with the detector
  disabled and restored. Injected process streams and verified host read order
  outside the blocking worker. Clarified the missing-date outcome.

- [x] (2026-12-20) Covered userless SSH remotes and replay through a fake
  API. Shared command grammar, durations and cancellation in `cli_common`.
  Replaced implicit mutable failure access with explicit updates.

- [x] (2026-12-20) Kept warning policy and bounded stderr in presentation.
  Covered all three uncertain outcome labels and human and JSON warning
  behaviour without a global recorder.

- [x] (2026-12-20) Separated dispatch, reconciliation and verification.
  Failed and empty recovery searches retain uncertainty and prefer the newest
  available retry delay.

## Surprises & discoveries

The first hosted coverage run exposed contention in the existing ledger test.
It now permits bounded lock deferrals while requiring all 100 writes. The next
hosted run passed both required jobs.

The existing watch command already provides behaviour-test infrastructure. The
reply scenarios reuse that infrastructure. The isolated child test exposed
octocrab loading an inherited certificate path. Bundled WebPKI roots removed
that dependency. The test now passes.

## Decision log

Use a singular token-file setting because the operator excluded randomized
selection. No selection port or fallback is needed.

## Outcomes & retrospective

The command uses the existing `DefaultRepo` and a reply-specific parser. The
provider probe returned HTTP 201 when posting to a nested reply. All three
replies named the original root `4989586321` in `in_reply_to_id`. The
[scratch PR](https://github.com/leynos/vk/pull/472) was closed without merging.
App authors had REST type `Bot` with the `[bot]` login suffix. Deleted and
mannequin authors were unavailable, so the command remains experimental.

## Revision note

Updated 19 December 2026 after approval, the nested reply probe and the
isolated child test. The parser stays in `src/reply/reference.rs` to keep the
comment-specific grammar independent of existing issue resolution.
