# Architectural decision record (ADR) 003: `vk watch` authenticates as a GitHub App

## Status

Accepted (2026-12-11). Amended by
[ADR 0012](adr-0012-shared-app-authentication-for-commands.md) (2026-12-24).
`vk watch` authenticates only as an installation of a GitHub App whose private
key the host operator holds; it never uses a personal token, and each
invocation mints its own short-lived, narrowly scoped token.

## Date

2026-12-13.

## Context and problem statement

`vk pr`, `vk issue`, and `vk resolve` authenticate with a personal token from
`--github-token`, `VK_GITHUB_TOKEN`, `GITHUB_TOKEN`, or `github_token` in the
configuration file. `vk watch` is different in kind: an agent leaves it running
for up to an hour, several run on one host at once, and its verdict decides
whether the agent proceeds. Three properties follow from that use.

- The credential must not be able to change anything. A personal token carries
  its owner's whole access, and nothing in the token tells `vk` otherwise.
- Concurrent watches must not exhaust a person's request allowance, nor one
  another's, without knowing it.
- The Event Streams preview, which lets a watch wait for a change rather than
  poll for one, is offered to App installations.

The design is in [VK watch design](../vk-watch-design.md) §4 and §7.

## Decision drivers

- A watch may be started by an agent with no person present, so it must not
  prompt, and must not inherit an interactive login.
- A leaked credential should expire within the hour and read only CI evidence.
- Every request, including the ones that authenticate, must be counted against
  one allowance shared by the watches on a host.
- A failure to authenticate must be distinguishable from a failure of CI.

## Options considered

| Option                              | Scope of a leaked credential       | Shared allowance     | Event streams |
| ----------------------------------- | ---------------------------------- | -------------------- | ------------- |
| A. Reuse the personal token         | Everything its owner can do        | The owner's, unknown | No            |
| B. `gh auth token` or a device flow | The login's scopes                 | The owner's, unknown | No            |
| C. App installation token (adopted) | Read CI evidence in one repository | The installation's   | Yes           |

_Table 1: Credential sources compared._

Option B also needs a mutable "active identity" on the host, which concurrent
agents would contend for.

## Decision outcome / proposed direction

Adopt option C.

- The App's identity is host configuration, not a preference: `app_id` and
  the path of the private key are read from `~/.config/vk/watch-host.toml` (key
  at `~/.config/vk/github-app.pem` by default), never from the `[cmds.watch]`
  layers or the command line. The environment can name another host file,
  through `VK_WATCH_HOST_CONFIG`, so it must be trusted as that file is.
- The key file must grant no access to group or others; `vk watch` refuses
  one that does, and reads it through a capability handle on its directory.
- Each invocation signs a JSON Web Token (JWT) valid for under ten minutes,
  finds the installation for the target repository, and exchanges the JWT for
  an installation token restricted to that one repository and to read
  permissions: `metadata`, `contents`, `pull_requests`, `checks`, and
  `statuses`, plus `administration` only under `--required`. A workflow run
  target asks for `metadata` and `actions` alone.
- A personal token is refused, not ignored: `--github-token` with `watch` is a
  usage error, and the environment and configuration tokens are never read.
- Keys, JWTs, and tokens are held in a type whose `Debug` output is redacted,
  and appear in no diagnostic, log event, snapshot, or ledger entry.
- Authentication requests are admitted through the same ledger as every other
  request (design §7), and failures exit with code 3, apart from a refused
  `administration` grant under `--required`, which is
  `requirements_unavailable` (exit 5): the App is authentic but cannot
  establish the policy.

## Known risks and limitations

- The operator must register and install the App and protect its key; the
  users' guide documents the steps. A host without the App cannot watch.
- `--required` on a repository with classic branch protection needs
  Administration: read, a broader grant than the rest; it is requested for
  those invocations only.
- A token is minted per invocation and not cached, so each watch spends two
  authentication requests. A cache would be a second secret at rest.
- Tokens are not revoked on exit; they expire within the hour.
- The behaviour against GitHub is established by tests against a local stand-in
  for its API. The permission set is to be confirmed by a run against GitHub
  before this record is treated as settled for the preview endpoints.

## Amendments

[ADR 0012](adr-0012-shared-app-authentication-for-commands.md) moves the App
sign-in, `watch-host.toml` loader, and shared request ledger into
`src/github_app/` so `vk pr`, `vk issue`, and `vk resolve` can use them. The
watch decisions above are unchanged: `vk watch` still uses read-only scopes,
never reads a personal token, and keeps `watch-host.toml` and
`VK_WATCH_HOST_CONFIG` for compatibility. ADR 0012 records the per-command
grants and the no-silent-fallback rule.
