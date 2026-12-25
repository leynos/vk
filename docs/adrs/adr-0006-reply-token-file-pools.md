# Architectural decision record (ADR) 0006: allow an explicitly selected token-file pool for replies

## Status

Accepted (2026-12-24). Amends [ADR 004](adr-0004-reply-token-pool-identity.md).
The single-POST, single-identity-per-invocation and lifecycle-exclusion
decisions stay in force.

## Date

2026-12-24.

## Context and problem statement

`vk reply` was implemented with one dedicated posting credential in
`[reply].github_token_file`. Operators provisioning several reviewer accounts
want to configure a pool of token files in the same trusted host table,
mirroring [Comenq's token-file configuration][^1]. A pool must not make
attribution unpredictable or turn a refusal into a credential rotation.

## Decision drivers

- Preserve the existing singular configuration unchanged.
- Keep credentials, paths, lifecycle policy and API origin under the default
  host configuration only.
- Make the chosen posting account explicit and visible before any write.
- Reject malformed, duplicate or unreadable pool members before HTTP access.
- Keep the one-POST guarantee, lifecycle exclusion and unknown-outcome
  reconciliation on one credential.

## Options considered

- Give `github_token_file` precedence over `github_token_files`: accepted keys
  could then select an account silently.
- Use the first entry or rotate through the pool: authorship becomes
  nondeterministic, and a refusal could switch accounts.
- Require the operator to name the final filename of the selected pool entry.
  Reordering the list remains harmless, and only one credential is sent.

## Decision outcome

Accept a TOML array of 1–64 path strings in `[reply].github_token_files`.
Require exactly one credential key: `github_token_file` and
`github_token_files` together produce `conflicting_token_sources`; an explicit
empty list produces `empty_token_pool`; absence, a bad type, an oversized list
or an invalid path produces `invalid_configuration`.

Pool paths retain the existing absolute and `~/` rules and additionally expand
a leading `${CREDENTIALS_DIRECTORY}/` through the injected `EnvSource`. The
directory value must be absolute and non-empty, and the relative suffix must be
non-empty without parent traversal; leading `./` components are normalized
away. Other leading placeholders are rejected before any token file is opened.

Add the CLI-only `--posting-credential NAME` option to `vk reply`, read from
the original CLI arguments rather than merged preferences. Names are the final
filenames and are matched case sensitively. A one-entry pool selects its sole
file when the flag is omitted; a larger pool requires the flag. Repeated paths
or names produce `duplicate_token_name`, a missing selector produces
`credential_selection_required`, and an unknown name or use with the singular
setting produces `unknown_reply_credential`.

After selection is valid, validate every pool member with the existing bounded
private-file reader and token parser, including unselected members. Equal
trimmed token values produce authentication error `duplicate_token_value`. Only
the selected token leaves the host loader. Diagnostics never echo token values,
paths, supplied names or raw I/O errors.

The command authenticates the selected credential once, keeps that client and
verified login through target reading, the single POST, read-back and bounded
reconciliation, and displays the login in preview output (`Posting as: @LOGIN`
and preview JSON `posting_login`). It never falls through to another token
after a refusal, rate limit or uncertain POST. The singular setting stays
unchanged, and `vk resolve` is unaffected.

## Consequences

Existing installations need no migration. A host with multiple pool entries
must pass `--posting-credential` on each invocation; the selector cannot come
from project configuration or an environment preference. Every pool member must
be readable, private and valid even when unselected, so an unreadable, exposed
or malformed file stops the command before any request; an expired selected
credential fails the identity preflight before any write. Authorship remains
one explicit account per invocation. This amends ADR 004's exclusion of a file
list and selection, while preserving its dedicated identity, trust boundary and
recovery rules.

[^1]: Comenq's [token-file configuration][comenq-config].

[comenq-config]: https://github.com/leynos/comenq/blob/main/packaging/config/comenqd.toml
