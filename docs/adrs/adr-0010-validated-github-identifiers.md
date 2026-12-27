# Architectural decision record (ADR) 0010: validate GitHub identifiers at adapters

Renumbered from 0007 on 2026-12-26 (duplicate number)

## Status

Accepted (2026-12-26). Applies the repository validation boundary in
[ADR 0012](adr-0012-shared-app-authentication-for-commands.md) across command
adapters.

## Date

2026-12-26.

## Context and problem statement

Issue and pull request numbers, comment IDs, repository names, review states,
commit SHAs, and account logins crossed multiple use cases as primitive values.
That let adapters repeat validation differently and made unrelated identifiers
interchangeable in internal calls. Reply also rejected some owner spellings
that reference parsing accepted.

## Decision drivers

- Reject malformed values before a privileged request or a watch verdict.
- Keep GitHub wire and user output stable for valid values, including unknown
  review states.
- Preserve path-safe repository aliases used by Enterprise Managed Users.
- Keep value validation independent of Git, HTTP, and command orchestration.

## Decision outcome

Construct validated values at the boundary that owns each input. A shared
`ResourceNumber` performs the signed GraphQL `Int` range check. A `CommentId`
cannot be supplied where a resource number is required, and review thread IDs
have their own non-empty type. `RepoSlug` validates owner and repository name
once and carries that pair through reference parsing, watch, and reply. Its
accepted ASCII punctuation follows the existing path-safe rule: underscores and
dots are accepted within a segment, while empty segments, `.` and `..`,
slashes, query characters, and other path-changing characters are rejected.
GitHub documents managed account names such as `mona-cat_octo`, so an owner
underscore is retained.

Review states use known variants with `Other(String)` for future states. Watch
plans and snapshots carry a validated full hexadecimal `CommitSha`; malformed
GitHub head values are protocol failures before a verdict. Reply distinguishes
a missing or unusable comment-author login from a validated login. The reply
adapter makes that distinction before composition, which still refuses an
unmentionable author.

Transport adapters convert values to strings or generated GraphQL fields only
when forming a request or public output. Constructors are pure and do not
discover repositories or fetch data.

## Consequences

Public repository construction now uses `RepoInfo::new` or `RepoInfo::parse`,
which reject unsafe names. Reply can accept path-safe Enterprise Managed User
owners that its earlier parser rejected. Watch rejects malformed provider head
SHAs instead of producing a snapshot. Unknown review states retain their
original text for display.

## References

- [Issue #502](https://github.com/leynos/vk/issues/502).
- [Issue #481](https://github.com/leynos/vk/issues/481).
- [GitHub Enterprise Managed User username considerations](https://docs.github.com/en/enterprise-cloud@latest/admin/managing-iam/iam-configuration-reference/username-considerations-for-external-authentication).
