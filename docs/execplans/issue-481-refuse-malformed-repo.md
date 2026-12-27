# Refuse malformed repository defaults

## Purpose

Issue #481 reports that a malformed explicit repository can silently fall back
to a Git remote. This can send a read or resolve request to another repository.
The finished command must reject the value before Git lookup or network access.

## Conformance basis

- [Issue #481](https://github.com/leynos/vk/issues/481) supplies the defect,
  three implementation tasks, and observable acceptance criteria.
- [VK design](../vk-design.md#repository-resolution-order) defines the
  `--repo`, `FETCH_HEAD`, `origin` precedence. Keep it for absent defaults.
- [Issue #504](https://github.com/leynos/vk/issues/504) will later separate
  parsing from Git and bound Git operations. This change supplies its common
  repository resolver without taking over that issue.
- [PR #525](https://github.com/leynos/vk/pull/525), for #469, already rejects
  malformed explicit defaults in the bare-reference and branch parsers. This
  plan starts from that draft PR and completes the remaining #481 contract.

## Scope and constraints

The CLI, environment, and configuration defaults must be checked before command
output, Git discovery, or API calls. This applies even when a full URL
identifies its own repository. A missing default retains the documented Git
precedence. `vk reply` keeps its dedicated validation path. Public reference
parsers must reject a malformed default when resolving a bare number.

## Milestone and acceptance

The issue's three tasks form one finished-change milestone. Build on PR #525.
Add a parsed `DefaultRepo` for command defaults, one shared resolver, and
command-line tests for invalid CLI, environment, and file values. Test a
`resolve` command in a repository with a valid origin and a loopback GitHub
endpoint. Assert that no request arrives. Run `make check-fmt`, `make lint`, and
`make test` in order, followed by Markdown gates. Publish a stacked draft PR
with `Closes #481` after the full local gates pass.

## Verification plan

First add a failing process regression for each input source and command. Then
implement the validation and run focused tests. Inspect the complete diff and
run the repository gates before publication. A plausible incorrect
implementation that still falls back to `origin` must fail the process test.

## Progress

- [x] Read issue, repository instructions, and repository resolution design.
- [x] Create the isolated worktree from PR #525 head `779fa5d`.
- [x] Record the baseline `make test` result for that head. Five existing
  `reply_bdd` tests failed during the unpinned run, with 62 passing.
- [x] Add 12 process regressions and observe all 12 fail against #525.
- [x] Implement the boundary validation and shared resolver. All 12 process
  cases and 1,313 binary unit tests pass after the change.
- [x] Validate and document the fix. `make check-fmt`, `make lint`, `make test`,
      `make markdownlint`, and `make nixie` pass on the original stack.
- [x] Rejoin the unpublished repair on #525 head `33bb1e0`. The ordered gates,
      including `make test-unstable-rest-resolve`, pass on the staged tree.
- [ ] Publish the rejoined milestone through the parent PR workflow.
- [x] Validate the subsequent ambiguous local-fetch repair. The focused
      discovery cases and full ordered gates pass on the staged tree.
- [ ] Publish the ambiguous local-fetch repair through the parent PR workflow.

## Surprises and discoveries

The public reference parser accepts raw defaults, while commands obtain a
merged string from `ortho_config`. The command boundary can validate the
selected value once and carry a parsed repository through both call sites. Pull
request 525 contains overlapping parser changes, so the #481 branch must be
based on its current head and the PR base must point to its branch. The
unchanged-head baseline failed five `reply_bdd` timing and output cases. Those
cases do not exercise this change. The final gate uses bounded CPU affinity and
one test thread to reduce host contention. The first full test gate also found
two App repository tests expecting the old error message. Their assertions now
require the new usage error and option name.

The #525 refresh added repository segment properties. The rejoined #481 tree
passes those properties. The subsequent issue assessment exposed two missing
Git discovery cases: a generic quoted `FETCH_HEAD` ref from an upstream remote,
and an HTTPS remote carrying a username. The parser now accepts both while
requiring a canonical GitHub URL authority. A process test also checks the
actual GraphQL owner and repository selected by a valid CLI override. The
configuration merger has a direct profile-layer test; the current `GlobalArgs`
does not enable an end-user profile selector.

The next assessment exposed a local `HEAD` fetch path whose quoted text looks
like a named ref. Such a record can select a different GitHub repository. A
failing regression reproduced it; discovery now accepts only canonical quoted
`refs/` names and rejects malformed names or multiple separators.

## Decision log

Keep the wider identifier unification assigned to #502. This change only
introduces the parsed default required to prevent a wrong-repository request.
Preserve #525's GitHub App authentication behaviour while changing the
repository default path. The merged `GlobalArgs` value remains a string because
`vk reply` uses its own parser. Only the `pr`, `issue`, and `resolve` boundary
validates and carries the parsed `RepoInfo`. Public library parsers still
accept raw text and reject an invalid default when it is needed for a bare
reference. Keep the URL authority check in repository parsing, then apply the
same validated repository interpretation to explicit defaults and Git remotes.
`FETCH_HEAD` cannot distinguish a path that exactly impersonates a ref
description. Keep the documented pull-ref heuristic, reject detectable
ambiguity, and recommend explicit `--repo` for untrusted fetch history.

## Risks

Configuration provenance is merged by `ortho_config`. Preserve a diagnostic
that identifies whether the malformed value came from `--repo` or the selected
configuration when the boundary can distinguish it.

## Outcomes and retrospective

The selected repository is now validated once before `pr`, `issue`, or
`resolve` runs. Invalid command-line, environment, and file values identify
their source and exit with usage status 2. A shared resolver retains the
documented precedence when no default is selected. All 12 new process cases
pass, including full URL references and a valid-origin checkout. The final test
gate passes with CPU affinity and one test thread. The earlier unpinned
baseline failure is recorded above and was not reproduced by that final gate.
The rejoined tree passes 23 repository process cases, 12 existing subcommand
precedence cases, the full ordered gates, and the optional REST gate. The
CodeScene staged delta reports no new issues. The later local-fetch repair adds
five ambiguous-path cases and two extended branch-name cases. Its focused
14-case discovery suite passes. The full test gate passed on repeat after one
existing, host-sensitive `reply_bdd` case failed under contention and then
passed in isolation; lint, optional REST, Markdown and CodeScene checks passed
on the same staged code tree.
