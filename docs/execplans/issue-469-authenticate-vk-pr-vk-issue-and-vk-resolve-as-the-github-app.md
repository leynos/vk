# Authenticate `vk pr`, `vk issue` and `vk resolve` as the GitHub App

## Outcome

On a host configured with `watch-host.toml`, `vk pr`, `vk issue`, and
`vk resolve` authenticate as a GitHub App installation instead of spending a
personal token's allowance. Each command mints one repository-scoped token with
only the permissions it needs, shares the existing host ledger, and reports an
App failure without silently falling back to another identity. Hosts without
the App keep their previous personal-token behaviour, and an explicit
`--github-token` still selects a personal token.

## Constraints and out-of-scope

- `vk watch` remains read-only, as ADR 003 requires.
- Under the App, `vk resolve --message` is refused before any request. On the
  personal path, `--message` posts with the personal token from
  `--github-token`, configuration, or the environment. The dedicated reply
  identity in ADR 004 belongs to `vk reply`.
- The App credential stays inside the metered adapter; keys and tokens never
  appear in logs, errors, or transcripts.
- Keep `watch-host.toml` and `VK_WATCH_HOST_CONFIG` for compatibility.
- No new dependency. Shared module files stay within the 400-line limit.
- Live changes to the GitHub App registration, installation grants, and a real
  `vk resolve` mutation require separate operator authorization.

## Decisions

- ADR 006 records the shared `src/github_app/` boundary, per-command scopes,
  identity selection, attribution, wider access risk, and `--message` refusal.
- `vk pr` requests `metadata: read` and `pull_requests: read`; the same scope
  covers branch lookup.
- `vk issue` requests `metadata: read` and `issues: read`.
- `vk resolve` requests `metadata: read` and `pull_requests: write`.
- Watch scopes keep their existing read-only permission sets.
- Operators should approve `issues: read` and `pull_requests: write` before
  upgrading an existing App-configured host.
- A `VK_WATCH_HOST_CONFIG` path that names no file is reported as an App
  configuration error; only a missing default `watch-host.toml` keeps the
  personal-token behaviour.

## Milestones

1. Extract App host configuration, credential provider, transport, and ledger
   into `src/github_app/`, keeping watch diagnostics in `src/watch/`.
2. Add per-permission access levels and command scopes while preserving
   read-only watch scopes.
3. Route `pr`, `issue`, and `resolve` through an App GraphQL adapter that owns
   the minted credential and meters every request; preserve personal-token
   behaviour and refuse `--message` under the App.
4. Verify unit and process tests, repository gates, documentation, and the
   accepted ADR updates.
5. Obtain separate authorization and observe live acceptance on a real private
   pull request: required permissions for `vk pr`, a live `vk resolve`, and
   whether the registered App needs `contents: write` for `resolveReviewThread`.

## Progress

- [x] Shared module extracted and watch modules rewired.
- [x] Permission model and per-command scopes added.
- [x] Command identity selection and App GraphQL adapter implemented.
- [x] `--message` refusal under the App implemented before any request.
- [x] Process tests added for scopes, failures, ledger accounting, and secret
      redaction.
- [x] Unit tests, process tests, unstable-rest-resolve tests, and repository
      gates pass.
- [ ] Live permission and mutation verification observed (pending operator
      authorization).

## Acceptance commands

```sh
cargo test --locked --bin vk
cargo test --locked --test app_auth_cli --test cli --test e2e --test watch_cli --test watch_bdd --test cli_boundaries
make test-unstable-rest-resolve
make test
make lint
make check-fmt
make markdownlint
```

## Notes

Community reports indicate `resolveReviewThread` may require `contents: write`
on some installations even when `pull_requests: write` is granted. The
implementation follows the issue's proposed scope; if live verification shows
the extra grant is required, revisit the permission decision explicitly rather
than widening silently.
