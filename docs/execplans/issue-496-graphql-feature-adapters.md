# Project GraphQL feature results into domain values

Status: COMPLETE. Owner: the #496 worktree. Delivery base: PR #572 at
`aaf7ffc`; publication depends on the #494 and #495 stack. Updated: 2026-12-27.

## Purpose and observable outcome

`vk pr` must select review discussions before loading continuation pages for
threads it will discard. A completed review thread must contain plain comments,
and command logic must not know GraphQL connection or generated response types.
The existing `vk pr` and `vk resolve` outcomes remain intact.

## Conformance basis

Issue #496 is part of #492. `docs/developers-guide.md` defines feature-owned
domain values and private `wire` adapters. `docs/vk-design.md` defines the
current review selection and resolver behaviour. ADR 0007 proposes a future
timeline projection under #478; this change preserves its domain boundary and
does not implement the proposed display order. #508 owns the pure review
command projection. #516 and #501 supply integration and error contracts.

## Constraints and tolerances

Keep the existing command output, missing-resource errors, 1,000-page bound,
and explicit discussion semantics. Do not edit the #494 transport or #495
pagination helper. Base the linear delivery branch on published PR #572 before
full gates or PR publication. No dependency, persisted format, or external API
change is approved. Stop and ask the parent agent if a wire or error contract
requires one. All source files must remain at most 400 lines.

## Verification plan

The selected discussion set must match resolution, outdated, file, and explicit
comment policy. An explicit comment may occur on any continuation page. An
unselected ordinary thread must cause no continuation request. Unit tests
exercise selection with plain values; scripted HTTP tests assert request counts
and errors. These tests reject a late file filter or an omitted continuation
request. There is no new unbounded algorithm or proof obligation: the existing
pagination cap and cursor checks remain in the API adapter. No formal proof or
model checking is proportionate for the finite selection predicate. The
external premise is GitHub's documented review-thread and comment connection
schema; scripted responses test our local projection.

Proposed BDD acceptance in `tests/features/pr.feature`: given two threads with
different paths and paginated comments, when `vk pr --file` selects one path,
then only that thread appears and the other thread's comments are not fetched.
The scripted HTTP test is the decisive check for the request count; the
existing BDD scenarios cover visible selection.

## Plan and milestone

EP-M1 is one finished change. First add an HTTP regression for skipping a
discarded comment page and run it red. Then define plain `ReviewThread`,
`ReviewComment`, `User`, and `PullRequestReview` in parent feature modules;
keep serde envelopes, generated operations, and conversion in private `wire`
modules. Put branch lookup and resolver ports beside their consumers in domain
terms. Pass selection into review-thread loading, select before continuation,
and update printer, summary, command tests, fixtures, and documentation. Base
the delivery branch on PR #495, then run focused and full gates. Recovery is to
keep this isolated worktree intact; all edits are reversible and no external
state is changed before publication.

Acceptance: the new regression fails before production changes and passes
afterward; plain selection tests pass; generated types do not cross feature
wire boundaries; `make check-fmt`, `make lint`, `make test`,
`make markdownlint`, and `make nixie` pass in that order. Review the full diff
and file lengths. Publish a draft PR with `Closes #496`, based on #495, once
those checks pass.

## Interfaces and dependencies

`review_threads::ReviewThread` owns `Vec<ReviewComment>`. `FetchOptions`
carries the resolved and outdated flags, ordinary file paths, and an optional
explicit comment number. The pure `should_load_thread` predicate decides if a
thread requires comment continuation; an empty first comment page with another
page is provisionally retained. `review_threads::wire` alone owns query
variables, response envelopes, GraphQL calls, and conversion into a pending
domain thread with `PageInfo`. `reviews::wire` performs equivalent conversion
for reviews. `branch_pr::PrForBranchFetcher` and
`resolve::graphql::ReviewCommentsFetcher` are parent-owned ports; their wire
implementations return only domain pages. No new crate, wire format, or
persisted format is needed. These adapters are owned by their feature;
unrelated callers should consume feature functions, not introduce a second
GraphQL projection.

## Concrete steps and recovery

Work in the `issue-496-unify-graphql-feature-adapters` delivery branch in the
existing Donkey worktree. Run the named review-thread regression red, then
green with `cargo test --bin vk --all-features review_threads`. From the
published PR #495 parent, run the resolve tests and `make check-fmt`,
`make lint`, `make test`, `make markdownlint`, and `make nixie` sequentially.
Keep build output in this worktree's default `target/`; put logs under the
dated task in `vk.scratch`. A failed command leaves no external state and can
be rerun after the source is corrected. Do not mark the plan complete or push a
milestone commit while a gate fails.

## Progress

- Baseline `cargo test --bin vk --all-features`: 1,436 passed on `33b9ede`.
- Red regression `file_selection_skips_discarded_comment_pages`: expected
  compiler error `FetchOptions has no field named files`.
- Green `cargo test --bin vk --all-features review_threads`: 32 passed,
  including request-count and empty-first-page regressions.
- Green `cargo test --bin vk --all-features`: 1,445 passed before relocating
  review and thread GraphQL calls into `wire`.
- Midbranch `make check-fmt`, `make lint`, `make test`, `make markdownlint`,
  and `make nixie` passed. The full test run includes trybuild warm-up and all
  binary and integration targets.
- The tested checkpoint `7896fbd` was pushed with a CI skip marker. A new linear
  delivery branch now starts at PR #572's `3bfe7b4` and replays that change
  without a merge commit. The resolver's plain-value test failed red on missing
  `ThreadCandidate` and `ThreadLookupPage`, then passed 12 tests after moving
  codegen and projection into `resolve/graphql/wire.rs`. A second wire
  missing-resource case brought the focused resolver suite to 13 passing tests.
- Removed obsolete public filter helpers after retargeting their mixed,
  empty, all, none, and file cases to the selection predicate.
- Final `make check-fmt`, `make lint`, `make test`, `make markdownlint`, and
  `make nixie` passed sequentially on the linear branch. The full test gate
  passed 1,449 binary tests and all integration targets.
- Replayed onto published #572 `aaf7ffc`; restored the resolver's nullable
  comment-ID evidence. A new scripted HTTP regression proved that a known
  hidden outdated discussion needs no continuation request. The final tree
  passed the ordered gates, optional REST and Rentaneko integration, and a
  CodeScene delta with no new findings.

## Surprises and discoveries

The current review command filters files after all thread continuations are
loaded. `FetchOptions::all` was unused and removed; `unresolved_current` is
test-only. The baseline resolver port returned generated `ResponseData`. An
empty initial comment page cannot decide a file filter when another page
exists, so that thread remains a candidate until its first comment arrives. The
tests cover both the skipped request and this provisional case. Whitaker
identified a 424-line test module after the new cases; removing a test-only
helper and its redundant test brought it below the repository's 400-line limit.

## Decision log

- 2026-12-26: Use one finished-change milestone because changing the thread
  representation requires updating all callers together. Keep an explicit
  comment search comprehensive, including later comment pages.
- 2026-12-26: Use ordinary unit and HTTP integration tests rather than formal
  verification; the selection state is finite and the pagination protocol is
  already tested in #495.
- 2026-12-26: Validate initial comment paths before selection so a file filter
  cannot hide malformed API data as absence.
- 2026-12-26: Preserve the published checkpoint branch as evidence and replay
  its patch on PR #572 to keep the GitHub stack linear. The sole cherry-pick
  conflict retained #495's shared traversal and the domain-owned branch port.
- 2026-12-27: Retain a known hidden outdated permalink without requesting its
  remaining comment pages; later-page targets still require continuation. Keep
  the review-thread hand-written envelope distinct from resolver codegen.

## Risks

The HTTP suite passed on the replayed #495 integration. #502 independently
changes review and resolve identifiers; reconcile its typed-domain changes in a
later stack step.

## Outcomes and retrospective

EP-M1 passed its red-to-green regressions, feature boundary inspection, file
length check, and all ordered repository gates. The linear delivery branch is
ready for draft PR publication. No generated GraphQL type crosses from the
feature wire modules into their parent use cases.

## Revision note

- 2026-12-26: Created after the approved #496 scope and red regression.
- 2026-12-26: Reconciled the published #495 parent, the linear stack branch,
  and the resolver's red-to-green evidence.
- 2026-12-26: Recorded final ordered gate evidence and EP-M1 acceptance.
