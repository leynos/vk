# Architectural decision record (ADR) 0005: isolate reply transport

## Status

Accepted (2026-12-19). Use the existing Hyper and rustls stack for `reply` and
preserve the native roots of the optional `resolve` REST client.

## Date

2026-12-19.

## Context and problem statement

[ADR 004](adr-0004-reply-token-pool-identity.md) originally selected bundled
roots through an octocrab feature. That feature is shared across the binary. It
changes the certificate authorities trusted by `resolve`, which supports an
operator-selected API endpoint and may depend on a private system authority.
Conversely, inherited certificate settings must never control where the
dedicated reply credential is trusted.

## Decision outcome

Amend only the transport paragraph in ADR 004. Leave the `resolve` decision in
[ADR 001](adr-0001-github-api-client-modernisation.md) intact. The reply REST
adapter builds a private Hyper client with WebPKI roots and an explicit
connection timeout through `hyper-timeout`, already used by octocrab. Disable
retries of cancelled requests. The adapter accepts paths built from validated
components, never follows redirects and records the response status before
decoding the body.

## Consequences

Both commands retain independent trust settings. The watch transport already
uses bundled roots, but its short request interface buffers the response and
cannot preserve the write status across cancellation. Only the reply adapter
owns the new connection pool. The loopback suite exercises hostile environment
settings, disconnected writes, redirects and interrupted response bodies.
