# Type GitHub identifiers at their boundaries

## Purpose

Issue #502 identifies primitive values that can be swapped or revalidated
inconsistently across commands, GraphQL, watch, and reply. This change gives
each important identifier one construction boundary and carries the resulting
type to the operation that uses it.

## Conformance basis

- [Issue #502](https://github.com/leynos/vk/issues/502) lists six type families
  and three acceptance checks.
- [Issue #481 plan](issue-481-refuse-malformed-repo.md) establishes strict
  repository segment validation before privileged work. Its PR #539 already
  supersedes the issue's claim that ordinary reference parsing accepts path and
  query delimiters, while reply's owner-character rule remains different.
- [Issue #504 plan](issue-504-separate-reference-parsing.md) separates pure
  reference parsing from Git discovery. This branch starts at its committed head
  `82abd6c` and preserves that boundary.
- [VK design](../vk-design.md), [watch design](../vk-watch-design.md), and
  [reply design](../vk-reply-design.md) define the affected contracts.

## Behavioural contracts and failure modes

- GraphQL issue and pull-request numbers fit its signed 32-bit argument. The
  conversion is performed once by a domain constructor; an out-of-range number
  returns the existing `InvalidNumber` error before an API call.
- Pull-request numbers, comment IDs, and thread IDs have distinct Rust types.
  A caller cannot pass one in a slot for another without an explicit
  conversion. Constructors reject invalid boundary values and tests cover their
  limits.
- One repository slug type carries validated owner and name through command,
  watch, and reply adapters. Existing #481 validation must not weaken; reply's
  strict hostname and reference grammar remain intact.
- Known review states are typed and unknown states retain their original text.
- Watch carries a validated full SHA through head policy and snapshots.
  Malformed GitHub SHA values fail as protocol errors before verdicts or output.
- Reply distinguishes a missing author login from a named user. The posting
  identity is validated once at the adapter boundary and passed to the service.

## Scope and constraints

Keep user-facing output for valid inputs and unknown review states stable. Do
not change authentication, request destinations, Git discovery, or the watch
verdict policy. Use feature-colocated types and no new dependency unless
existing wrappers cannot express the contract. API and wire adapters may
convert typed values to primitive transport fields only at the final boundary.
The shared `RepoSlug` is a pure value type, not a filesystem or network port.

## Delivery sequence and acceptance

Implement one family at a time in this order: resource numbers, comment and
thread IDs, repository slug, review state, watch commit SHA, and reply login.
For each family, add a boundary test that rejects a plausible incorrect
implementation, integrate callers, and run focused tests before moving on.
Checkpoint commits carry `[skip ci]` as the final body line and are pushed
after their local gates pass. The last commit completes one finished-change
milestone and omits the marker. The resulting draft PR stacks on #555 and
closes #502.

The final acceptance gates are `make check-fmt`, `make lint`, `make test`,
`make markdownlint`, and `make nixie`, in order. Confirm that the signed 32-bit
range check appears once in production, a `CommentId` cannot be used as a
pull-request number, and every new constructor has boundary tests.

## Verification plan

The unchanged #504 head passed all repository gates, including 1,310 binary
tests and the process suites, and is the before-change baseline. Unit tests
cover constructors and unknown review states; compile-time tests cover the
unmixable ID surface if a public signature is involved. Existing process and
behavioural suites guard command, watch, and reply wiring. After each family,
run the focused suites it affects. Inspect the complete diff and run final
repository gates before publishing.

## Progress

- [x] Reconcile the stale validation premise on issue #502 and retain its
      remaining typed-identifier scope.
- [x] Create the separate worktree from #504 head `82abd6c` with `git donkey`.
- [x] Resource number and comment/thread ID families integrated.
- [x] Repository slug consolidated, including managed-user aliases.
- [x] Review state, SHA, and login families integrated.
- [x] Full gates pass and stacked draft PR #570 is published.

## Surprises and discoveries

The #481 branch already rejects unsafe path and query delimiters through
`repo_segment::is_valid_segment`, but reply still rejects owner dots and
underscores that ordinary references currently accept. GitHub documents
[Enterprise Managed User names with underscores](https://docs.github.com/en/enterprise-cloud@latest/admin/managing-iam/iam-configuration-reference/username-considerations-for-external-authentication),
so the shared slug retains the #481 path-safe rule and reply must accept those
owners. The #504 branch's exact commit supplies a passing unchanged-head
baseline, avoiding another cold before-change build. `RepoInfo` appears in
public signatures, so `RepoSlug` and its read-only component view are public
while construction validates both segments. The review state keeps the
hand-written GraphQL envelope so unknown wire values survive schema evolution.
The reply posting identity is returned by the adapter as `Login`; the service
no longer repeats its validation.

## Decision log

Use a single checked resource-number core for the GraphQL signed range and
distinct wrappers at command and resolve boundaries. Preserve unknown review
states with an `Other(String)` case. Preserve a missing reply author as an
explicit case. Record the long-lived type and ownership decisions in an ADR and
link it from the design document before final acceptance. The shared slug
follows the #481 path-safe rule rather than reply's older owner-character
subset. `CommitSha` stays typed through watch head policy and snapshots; output
is converted to strings at serialization boundaries. ADR 0010 records these
representation and ownership decisions.

## Risks

Changing watch snapshot and reply domain fields has wide fixture impact.
Validate the external boundary first, then update internal fixtures without
loosening constructors. A typed repository migration may expose previously
accepted unsafe text; preserve the #481 rule and document any actual
compatibility change in the user's guide.

## Outcomes and retrospective

The binary suite passed 1,350 tests after SHA and review-state integration,
including protocol regressions for malformed pull request and run heads. After
moving reply identity validation into the adapter, the focused reply suite
passed 156 tests. The full `make test` gate passed twice, including 1,358
binary tests, two compile-fail tests, and all integration suites.
`make check-fmt`, `make lint`, `make markdownlint`, and `make nixie` passed.
The finished change is [draft PR #570](https://github.com/leynos/vk/pull/570),
stacked after #555 in stack #540. Hosted checks remain for PR review and
eventual readiness.
