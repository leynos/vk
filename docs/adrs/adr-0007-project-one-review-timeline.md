# Architectural decision record (ADR) 0007: Project one review timeline

Renumbered from 0006 on 2026-12-24 (duplicate number).

## Status

Proposed.

## Date

2026-12-22.

## Context and problem statement

The existing review summary collapses repeated reviews by the same author.
Starting from surviving threads also loses submissions without comments. An
agent needs stable references and a way to put aside noisy announcements
without suppressing new work or changing GitHub.

## Decision drivers

- A reviewer can submit several independent findings in one review.
- A later review can change the decision without opening a thread.
- A terminal and an automation client should agree on what is visible.

## Requirements

### Functional requirements

- Preserve chronological review groups, conversations and empty submissions.
- Suppress an individual announcement locally while retaining its threads.

### Technical requirements

- Separate provider pagination, selection, persistence and presentation.
- Preserve discussion references and expose a versioned machine contract.

## Options considered

### Option A: Extend the summary printer

A separate JSON traversal could reuse the current printer for terminals. The
summary has already discarded identities required to reconstruct the timeline.
Separate filters could also disagree after a local visibility change.

### Option B: Project one ordered model

Join provider objects by identity before applying a local visibility snapshot.
Render the same selected page in each mode. This requires more reads and a
bounded assembly policy.

| Criterion         | Summary printer | Ordered model     |
| ----------------- | --------------- | ----------------- |
| Repeated reviews  | Collapsed       | Distinct          |
| Visibility policy | Per renderer    | Shared            |
| Read cost         | Threads first   | Three collections |

_Table 1: Comparison of options._

## Decision outcome / proposed direction

Adopt option B as described in the [design](../vk-pr-agent-design.md). The unit
of chronology is a submission or top-level comment. A discussion stays with its
root. Hiding a banner removes only the banner's content.

## Goals and non-goals

- Goals include deterministic rendering and reversible local suppression.
- Non-goals include changing review decisions, resolving threads, synchronizing
  preferences across hosts or introducing a GitHub write permission.

## Migration plan

1. Verify the new projection against paginated fixtures.
2. Deliver the renderers and local state commands together with help and
   compatibility notes.

## Known risks and limitations

- Concurrent edits can invalidate a continuation.
- A shared operating-system account also shares its default visibility file.
- Keeping a discussion intact can put a late reply before an earlier event.

## Outstanding decisions

Confirm the proposed page and resource limits against representative large pull
requests before accepting this record.

## Architectural rationale

A pure projection gives the CLI one place to enforce chronology and visibility.
GitHub and local storage remain replaceable adapters. A renderer needs neither
credentials nor file access.
