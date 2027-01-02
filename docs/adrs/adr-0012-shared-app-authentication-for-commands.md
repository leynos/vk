# Architectural decision record (ADR) 0012: share GitHub App authentication across commands

## Status

Accepted (2026-12-24). Amends [ADR 003](adr-0003-watch-app-authentication.md)
and [ADR 004](adr-0004-reply-token-pool-identity.md).

## Date

2026-12-24.

## Context and problem statement

`vk pr`, `vk issue`, and `vk resolve` authenticate with a personal token from
`--github-token`, `VK_GITHUB_TOKEN`, `GITHUB_TOKEN`, or `github_token` in the
configuration file. Those requests spend the person's allowance and carry all
of that person's repository access. `vk watch` already authenticates as a
GitHub App installation with a short-lived, repository-scoped token and shares
a host-local request ledger, but that code lived under `src/watch` and could
only request read permissions.

The commands need the same trust boundary, the same ledger, and only the
permissions each operation performs. Existing hosts must not have to rewrite
their configuration, and an explicit personal-token choice must remain
available.

## Decision drivers

- Least privilege: one installation, one repository, and only the access the
  command uses.
- Predictable identity: an App failure must not silently become a personal
  token request.
- Backward compatibility for hosts without the App and for existing host
  configuration files.
- No credential in logs, diagnostics, snapshots, or transcripts.
- Replies keep the dedicated posting identity required by ADR 004.

## Options considered

| Option                                          | Identity on App hosts       | Failure behaviour             | Compatibility       |
| ----------------------------------------------- | --------------------------- | ----------------------------- | ------------------- |
| A. Keep personal tokens everywhere              | Personal                    | Unchanged                     | Unchanged           |
| B. Require the App everywhere                   | App                         | Failure, no personal fallback | Breaks unconfigured |
| C. App where configured, CLI override (adopted) | App unless `--github-token` | Failure, no silent fallback   | Personal on others  |

_Table 1: Identity policy options._

## Decision outcome

Adopt option C.

- Shared App sign-in, host configuration, transport, and the request ledger
  live in `src/github_app/`. `src/watch/` keeps watch diagnostics, policy, and
  stream behaviour; its token scopes remain read-only.
- The host file keeps the name `watch-host.toml`, and `VK_WATCH_HOST_CONFIG`
  keeps naming an alternative file. Renaming would break every existing
  installation for no security gain; the environment override remains trusted
  because it selects the file that supplies identity and origin.
- Identity selection for `pr`, `issue`, and `resolve` is:
  1. An explicit non-empty `--github-token` selects the personal path.
  2. Otherwise, a configured host selects the App.
  3. A host without host configuration keeps the existing personal-token
     precedence and anonymous behaviour.
  4. A configured host with a missing explicitly named file, invalid file,
     unreadable key, uninstalled App, or withheld permission reports that
     failure and does not fall back to a personal token.
- A token scope carries an access level per permission. Commands request:

| Command                   | Repository permissions                                              |
| ------------------------- | ------------------------------------------------------------------- |
| `vk pr`                   | `metadata: read`, `pull_requests: read`                             |
| `vk issue`                | `metadata: read`, `issues: read`                                    |
| `vk resolve`              | `metadata: read`, `pull_requests: read`, `contents: write`          |
| `vk watch` (pull request) | `metadata`, `contents`, `pull_requests`, `checks`, `statuses`: read |
| `vk watch --required`     | the pull-request set plus `administration: read`                    |
| `vk watch` (workflow run) | `metadata`, `actions`: read                                         |

Every token is narrowed to one repository. `vk pr` requests the read scope
before its branch lookup so auto-detection uses the same token as the review
data it later reads.

- GitHub attributes a resolution to the App installation, not to a person.
  This is accepted for `vk resolve`, including interactions with review bots;
  bots that react to resolution should account for the App identity rather than
  expecting a human account.
- Approving `issues: read` and `contents: write` widens the App's
  installation grant. With `contents: write`, anyone holding the private key
  can mint a token that changes repository contents. The tested GitHub mutation
  refused a token with `pull_requests: write` alone, so `vk resolve` requests
  the proven `pull_requests: read` and `contents: write` combination. The key
  remains owner-only (`chmod 600`), host configuration remains outside
  worktrees, and operators should approve the added grants before upgrading
  App-configured hosts.
- Under the App identity, any supplied `vk resolve --message` value, including
  empty or whitespace-only text, is refused before any credential or request.
  The App adapter does not use the REST reply helper: on the non-App path,
  `--message` posts with the personal token only when `unstable-rest-resolve`
  is enabled. Without that feature, no reply is posted. The dedicated reply
  identity in ADR 004 belongs to `vk reply`.
- App GraphQL reads retry transient transport failures and server errors for at
  most three attempts, with a fresh ledger admission for each attempt.
  Mutations are sent once. When a mutation response is lost, fails to decode,
  or carries no resolved-thread payload, `vk resolve` reports an uncertain
  outcome and tells the user to check the review thread before retrying. A
  rate-limited HTTP 403 reply is classified as a rate limit rather than a
  permission refusal.
- Repository owner and name segments are validated as path-safe before an App
  request is signed or sent, so repository text cannot change the request
  target. An explicitly supplied default repository that fails validation is
  rejected rather than replaced by `FETCH_HEAD` or `origin`.
- The App credential stays inside the metered adapter. Installation tokens are
  sent only through `ApiClient` and admitted and settled by the shared
  `FileBudget`; they never pass through the personal GraphQL client's
  environment-selected endpoint or the REST reply helper. Keys, JWTs, and
  tokens are redacted in `Debug` output. App diagnostics classify failures
  without retaining response text, and App transcript entries record only the
  GraphQL operation and HTTP status.

## Consequences

Hosts with the App configured start using it for `pr`, `issue`, and `resolve`
after upgrading; the installation must approve the command's grants. Hosts
without host configuration keep their previous behaviour. The shared ledger
counts requests from all App-authenticated commands, so reserves and cooldowns
apply across them.

The behaviour is verified against a local GitHub stand-in and the existing
watch suites. The process tests cover the per-command scopes, identity
selection, endpoint isolation from environment overrides on both success and
App failure, shared ledger admission across commands and `vk watch`, paginated
fork and resolved-discussion lookups, retries, uncertain mutation outcomes, and
minted-JWT and echoed-token redaction in errors and transcripts. Live
verification on a private repository confirmed that `vk issue` can read issues
and `vk pr` can fetch reviews and display a discussion with its diff hunk.
GitHub refused to resolve a thread with `pull_requests: write` and no
`contents: write`. On a fresh draft, `vk resolve` resolved a new thread with
`metadata: read`, `pull_requests: read`, and `contents: write`. The wider
contents grant is therefore an explicit security cost of App resolution. Both
drafts were closed without merging and their branches removed.
