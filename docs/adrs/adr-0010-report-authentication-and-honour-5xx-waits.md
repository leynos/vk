# Architectural decision record (ADR) 0010: Report authentication and honour 5xx waits

## Status

Accepted (2026-12-27). Report HTTP 401 from response headers and apply the
existing bounded server wait to all HTTP 5xx responses with `Retry-After`.

## Date

2026-12-27.

## Context and problem statement

ADR 0009 made ordinary 401 responses permanent and gave HTTP 503 a bounded
server-directed wait. Body collection still delayed a stalled 401 until the
request deadline. An oversized 401 could then lose the authentication
diagnostic. HTTP 500 and 502 responses with `Retry-After` used exponential
backoff, potentially retrying before the server's requested delay.

## Decision drivers

- A known bad token should be reported promptly, even if its response body
  stalls.
- A known body-size violation should remain visible when the server advertises
  its length.
- Read retries should not precede a server-directed wait on any retryable 5xx.
- The rate-limit category and HTTP server refusal must remain distinct.

## Options considered

### Read every error body before classifying status

This preserves the response excerpt but makes a permanent 401 wait for a
stalled body. It is rejected.

### Classify 401 from headers and apply 5xx wait hints

The transport reports HTTP 401 as soon as headers arrive. If `Content-Length`
exceeds the body cap, the error names both authentication and the size limit.
The client honours `Retry-After` on any HTTP 5xx within ADR 0009's accumulated
wait budget. This option is adopted.

## Decision outcome

HTTP 401 takes one attempt and does not wait for its body. A chunked body with
unknown length is not measured, because reading it would delay the permanent
authentication result. The client uses a typed server-refusal source carrying
status and duration for 5xx waits. Without a usable wait hint, ordinary 5xx
backoff remains in force. Rate limits retain their separate typed source and
no-hint policy from ADR 0009; mutations remain single-attempt operations.

## Known risks and limitations

Prompt 401 classification omits a response-body excerpt and cannot identify an
oversized chunked body. A misleading `Content-Length` may report a size
violation without consuming the body, consistent with the bounded collector's
existing advertised-length rule.

## Architectural rationale

The transport classifies the permanent authentication response and preserves
header evidence. The GraphQL client owns retry timing and the operation-aware
wait budget. Neither boundary treats an HTTP 5xx as a GitHub rate limit.
