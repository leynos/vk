# Architectural decision record (ADR) 004: use one dedicated posting identity for replies

## Status

Amended by ADR-0005 (2026-12-19) and
[ADR 0006](adr-0006-reply-token-file-pools.md) (2026-12-24) and
[ADR 0012](adr-0012-shared-app-authentication-for-commands.md) (2026-12-24).

Accepted for the experimental command on 19 December 2026. The original 14
December proposal was amended before implementation to exclude account
selection. The existing filename preserves incoming links.

## Date

2026-12-19.

## Context and problem statement

A reply sends a public notification. Operators need to know which account will
send it, even if a project selects a different configuration file or the shell
already has a GitHub token. The lifecycle account is the account responsible
for maintaining the pull request. The operator requires replies to use a
separate identity.

## Decision drivers

- Preserve predictable authorship and isolate credentials from repository
  settings.
- Reject an unknown or matching lifecycle identity before posting.
- Stop after one write attempt, including on transport errors and rate limits.
- Keep secrets out of command arguments, diagnostics, traces and snapshots.

## Options considered

- The global personal token can belong to the lifecycle account.
- Selecting among multiple credentials makes attribution unpredictable.
- A dedicated token file gives the host operator control over one account and
  allows the command to check both identities before posting.

## Decision outcome

Use the third option. Only the checked default host configuration can supply
`[reply].github_token_file`, the API origin and the lifecycle identity policy.
Require one private regular file with a single token. No list, automatic
selection, environment override or fallback is supported. A token failure ends
the invocation.

An explicit `lifecycle_login` takes precedence. Without that setting, require
`trust_gh_lifecycle_account = true` before running a bounded, isolated
`gh api user` child. Compare its login or the configured login with the posting
token's authenticated login, ignoring ASCII case. Reject a match.

The [reply design](../vk-reply-design.md) specifies the trust boundary, request
order, duplicate checks and recovery. The REST adapter uses octocrab as in
[ADR 001](adr-0001-github-api-client-modernisation.md). The shared octocrab
build selects bundled WebPKI roots to prevent environment variables from
overriding certificate trust. This also affects the optional REST transport for
`resolve`.

## Consequences

An operator must provision a separate account with comment access. Switching
the active GitHub CLI account invalidates the trust assertion unless it still
identifies the intended lifecycle account. Explicit configuration avoids that
dependency. The login check establishes identity at invocation time. It cannot
defend against another process able to rewrite both trusted files.

## Amendments

[ADR 0005](adr-0005-isolate-reply-transport.md) replaces the shared certificate
root selection above with a reply-specific Hyper client. The identity decision
is unchanged.

[ADR 0006](adr-0006-reply-token-file-pools.md) replaces the exclusion of a
token file list with an ordered pool that requires explicit selection by
filename for multiple entries. The singular setting, dedicated identity and
lifecycle exclusion remain unchanged.

[ADR 0012](adr-0012-shared-app-authentication-for-commands.md) moves `vk pr`,
`vk issue`, and `vk resolve` to optional GitHub App authentication. Because ADR
004 rejects the App for the `vk reply` command, `vk resolve --message` is
refused whenever the App identity is selected; on the personal path,
`--message` posts with the personal token only when `unstable-rest-resolve` is
enabled. Without that feature, no reply is posted. The REST reply helper is
never used with an App installation token.
