# Architectural decision record (ADR) 0009: Bound GraphQL read retries

## Status

Accepted (2026-12-26). Retry only typed transient failures of a parsed named
query, and honour server-directed rate waits within the request timeout budget.

Amended by ADR 0010 (2026-12-27).

## Date

2026-12-26.

## Context and problem statement

The GraphQL client's generic retry loop treated every request-context error as
transient. Completed HTTP 401, 403 and 404 responses, oversized bodies and
invalid endpoint URLs therefore repeated six times. The POST transport also
made an ambiguous mutation failure eligible for replay. ADR 0001 preserved that
historical classification during a transport change, and ADR 0008 stopped blind
rate-limit retries. Neither decision settles the corrected retry policy.

## Decision drivers

- Permanent failures should return after one attempt and retain a typed status
  or failure category.
- A read may recover from a connection failure, timeout, broken body or HTTP
  5xx, but a completed HTTP 401 should name authentication.
- A server-directed rate wait must fit a finite budget; an absent or excessive
  hint must remain visible to the caller.
- A generic GraphQL POST can carry a mutation whose effect is uncertain after
  a connection or server failure.

## Options considered

### Continue retrying all request-context errors

This preserves the old backoff implementation but repeats permanent failures
and can replay a write. It is rejected.

### Classify failures and operation types before retry

Use a numeric HTTP status variant, typed transport failures and a parsed
GraphQL document. A named query may retry a transient failure. A mutation,
subscription, malformed document or unmatched operation is sent once. This
option is adopted.

## Decision outcome

Use `graphql-parser` 0.4.1, already present in the lock file, as an explicit
runtime dependency to identify the named operation. Parsing is confined to the
pure operation-kind helper. Unknown operations default to no replay.

For a read, retain the existing `backon` jittered exponential schedule and
attempt count for ordinary transient failures. An explicit GitHub rate limit
uses the server's delay only when the accumulated wait fits `RetryConfig`'s
existing `request_timeout` value; the default wait cap is 30 seconds. If the
hint is absent, exceeds the remaining cap, or attempts are exhausted, report
the refusal and its available delay. Mutations are never retried after a failed
attempt, including an HTTP 5xx.

An HTTP 503 with `Retry-After` follows the same bounded wait rule, while
remaining a server refusal rather than a rate limit. Without a usable hint it
uses ordinary 5xx backoff. A completed ordinary 4xx status remains permanent
even if its body stalls or fails; a body exceeding the size limit stays a body
limit even when the response also signals a rate limit.

## Known risks and limitations

A query can perform effects in a provider resolver despite its GraphQL type;
the policy relies on GraphQL's query/mutation distinction. The wait cap is a
retry-wait budget, while each HTTP attempt keeps its own timeout. A failed read
can therefore take longer than one `request_timeout` interval.

## Architectural rationale

Operation classification and retry eligibility are pure decisions. The GraphQL
client owns sleeps, request attempts and telemetry. Transport code retains
typed causes without deciding whether an operation may be replayed.

## Amendments

ADR 0010 extends the bounded server wait from HTTP 503 to any retryable HTTP
5xx with `Retry-After`. It also reports HTTP 401 from response headers before
body collection; an advertised oversized body retains both diagnostics.
