# Separate reference parsing from repository discovery

## Purpose

Issue #504 reports that parsing a bare reference starts synchronous Git
processes and turns discovery failures into missing repositories. A parsed
reference should identify its resource and optional explicit repository.
Commands then resolve missing context with bounded, fallible Git operations.

## Conformance basis

- [Issue #504](https://github.com/leynos/vk/issues/504) defines the defect and
  acceptance checks.
- [VK design](../vk-design.md#repository-resolution-order) defines default,
  fetched upstream, then origin precedence.
- [Issue #481 plan](issue-481-refuse-malformed-repo.md) requires explicit
  defaults to fail before discovery or network access.
- The reply command already has bounded async Git discovery; retain its
  exact-host remote validation and failure behaviour while sharing the runner.

## Scope and constraints

Parsing is pure and returns an optional repository. Command orchestration
resolves absent context. A single bounded async Git adapter owns child process
launches and `FETCH_HEAD` reading. Explicit full URLs do not start Git. Missing
Git executables, malformed Git state and oversized output remain errors;
genuine absent remotes remain absence. Preserve the reply command's distinct
error mapping. Test fixtures may still launch Git to construct repositories.

## Milestone and acceptance

The issue's two tasks form one finished-change milestone stacked on #481. Pure
parser tests must run without a repository. Process tests must distinguish
missing Git from missing remote, and show full URLs do not launch Git. Run
`make check-fmt`, `make lint`, `make test`, `make markdownlint`, and
`make nixie` in order before the milestone commit. Publish a draft PR with
`Closes #504`.

## Verification plan

First exercise parser and discovery failure cases against the existing code.
Then integrate the shared async adapter, run focused tests, inspect the diff,
and run all repository gates. A parser that starts Git or maps a failed spawn
to absence must fail the regression tests.

The review regression suite runs six properties with 256 cases each. They cover
arbitrary ref segments, valid segments, complete refs, exact GitHub hosts, and
canonical and non-canonical quoted fetch descriptions. Named cases exercise
both byte caps at the limit and one byte either side, process and file-read
deadlines, non-regular files, and child working directory selection.

## Progress

- [x] Read issue, repository instructions, #481 design and reply discovery.
- [x] Create the isolated #504 worktree from the #481 milestone commit.
- [x] Complete parser, adapter and command integration.
- [x] Pass focused tests and full gates: `make check-fmt`, `make lint`,
      `make test`, `make markdownlint`, and `make nixie`.
- [x] Publish the stacked draft [PR #555](https://github.com/leynos/vk/pull/555)
      on #539.

## Surprises and discoveries

The existing reply reader already opens Git-reported files through a
non-blocking, regular-file-checked capability helper. A baseline `make test`
run overlapped the first edits: its compile-only stage completed, but its
trybuild stage saw temporary code and failed. That run is not baseline
evidence; final validation must cover the complete implementation. No
standalone red run was captured for the new process cases before the refactor.
The initial all-bin run exposed one real regression: outside a Git repository,
the shared adapter treated the absent origin as a Git failure. The focused
rerun passed after classifying that exact absence.

## Decision log

Keep the reply parser's dedicated reference grammar and failure taxonomy. Share
only Git discovery and bounded child-process handling. Carry an optional
repository out of parsing, and let each command resolve it before selecting the
API identity or scope.

## Risks

Asynchronous command signatures affect fixtures and tests. A `FETCH_HEAD` read
on a blocking worker can outlive cancellation, so the regular-file and size
checks remain essential and the operation has a deadline.

## Outcomes and retrospective

Parsing now returns a repository only when the reference or explicit default
supplies one. Commands use the shared bounded async Git adapter for missing
context, and reply retains its dedicated failure mapping. A full binary suite
of 1,310 tests passed, as did five new process regressions and the required
local gates. The draft was published as #555.
