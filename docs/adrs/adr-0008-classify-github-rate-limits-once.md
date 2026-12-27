# Architectural decision record (ADR) 0008: Classify GitHub rate limits once

## Status

Accepted (2026-12-26). Interpret GitHub rate-limit evidence in one pure
classifier while retaining each command's own response policy.

Amended by ADR-0009 (2026-12-26).

## Date

2026-12-26.

## Context and problem statement

The GraphQL client, reply command and watch stream interpreted rate-limit
responses independently. Retry delays and the distinction between a permission
denial and a rate limit could drift. ADR 0001 treated the earlier generic
GraphQL retry classification as a behaviour-preservation constraint during a
transport migration; that does not settle how explicit GitHub rate limits
should be handled now.

## Decision drivers

- A plain HTTP 403 is a permission denial unless the response supplies
  rate-limit evidence.
- GitHub can signal a secondary limit through HTTP 403 or 429, or through a
  GraphQL error in an HTTP 200 response.
- `Retry-After` can contain seconds or an HTTP date; the primary reset header
  contains epoch seconds.
- A refused write must not be replayed without the owning command's policy.

## Options considered

### Keep interpretation in each adapter

Each adapter would parse status, headers and messages independently. This keeps
each code path local but allows classification and delay parsing to diverge.

### Share interpretation and retain adapter policy

A pure classifier receives bounded response facts and an observation time. It
returns the limit kind and optional wait instruction. The GraphQL client
reports the refusal, reply stops after a refused write, and watch applies its
existing budget to the suggested wait. This option is adopted.

## Decision outcome

Use `src/github_rate_limit.rs` for the shared classification and delay parser.
The classifier performs no I/O or retry. A 403 without rate-limit evidence
remains a permission error. An explicit GraphQL rate limit no longer enters the
generic retry loop; its error reports the suggested delay when available.

## Known risks and limitations

GitHub can change its response wording. Status and headers take precedence over
message text where available. If GitHub gives no usable delay, the caller must
apply its own bounded policy or report that the delay is unspecified.

## Architectural rationale

Interpretation belongs to a pure policy module. Transport adapters retain the
effects and command-specific retry decisions, which prevents shared parsing
from silently coupling read and write behaviour.

## Amendments

ADR-0009 permits a named GraphQL query to retry after an explicit rate limit
when GitHub's delay fits the bounded wait budget. Mutations remain single-shot.
The shared classifier and adapter ownership remain unchanged.
