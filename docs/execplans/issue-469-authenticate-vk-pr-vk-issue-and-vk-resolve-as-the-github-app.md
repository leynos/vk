# Authenticate `vk pr`, `vk issue` and `vk resolve` as the GitHub App

## Outcome

On a host configured with `watch-host.toml`, `vk pr`, `vk issue`, and
`vk resolve` authenticate as a GitHub App installation instead of spending a
personal token's allowance. Each command mints one repository-scoped token with
only the permissions it needs, shares the existing host ledger, and reports an
App failure without silently falling back to another identity. Hosts without
the App keep their previous personal-token behaviour, and an explicit non-empty
`--github-token` still selects a personal token.

## Constraints and out-of-scope

- `vk watch` remains read-only, as ADR 003 requires.
- Under the App, any supplied `vk resolve --message` value is refused before
  any credential or request in every build. On the personal path, `--message`
  posts with the personal token from `--github-token`, configuration, or the
  environment only when `unstable-rest-resolve` is enabled; default builds
  reject `--message` with `VkError::ReplyUnavailable` before any request. On a
  host with App configuration, a personal reply requires a message and a
  non-empty `--github-token` override. The dedicated reply identity in ADR 004
  belongs to `vk reply`.
- The App credential stays inside the metered adapter; keys and tokens never
  appear in logs, errors, or transcripts.
- Keep `watch-host.toml` and `VK_WATCH_HOST_CONFIG` for compatibility.
- No new dependency. Shared module files stay within the 400-line limit.
- Live changes to the GitHub App registration, installation grants, and a real
  `vk resolve` mutation require separate operator authorization.

## Decisions

- ADR 0012 records the shared `src/github_app/` boundary, per-command scopes,
  identity selection, attribution, wider access risk, and `--message` refusal.
- `vk pr` requests `metadata: read` and `pull_requests: read`; the same scope
  covers branch lookup.
- `vk issue` requests `metadata: read` and `issues: read`.
- `vk resolve` requests `metadata: read`, `pull_requests: read`, and
  `contents: write`, as the live private-repository test established.
- Watch scopes keep their existing read-only permission sets.
- Operators should approve `issues: read` and `contents: write` before
  upgrading an existing App-configured host.
- A `VK_WATCH_HOST_CONFIG` path that names no file is reported as an App
  configuration error; only a missing default `watch-host.toml` keeps the
  personal-token behaviour.
- The resolution flow exposes a `ResolutionApi` port in `src/resolve/flow.rs`.
  `GitHubResolution` in `src/resolve/github.rs` serves the personal path with
  GraphQL and optional REST reply; `AppResolution` in `src/resolve/app.rs`
  adapts any `GraphqlExecutor` for the App path and refuses a reply before any
  request. `run_resolve` builds the options and `resolve_failure` wording for
  either adapter. The personal executor keeps
  `BadResponse("missing resolveReviewThread")` for a null mutation payload; the
  App executor overrides `mutation_unconfirmed` to report
  `VkError::AppMutationUncertain` with thread-check guidance.
- Structured GraphQL error types (`RATE_LIMITED`, `FORBIDDEN`, `NOT_FOUND`) take
  precedence over message text; message matching is only a fallback. This
  prevents a repository name containing `permission` from misclassifying a
  `NOT_FOUND` response.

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
- [x] Assessment repairs implemented: sanitized App diagnostics and
      metadata-only App transcripts, uncertain mutation outcomes, repository
      segment validation, refusal of every supplied App `--message`, and
      bounded read retries with fresh ledger admission per attempt.
- [x] Process coverage added for shared ledger admission across commands and
      `vk watch`, paginated fork branch lookup, resolved discussion fragments,
      and echoed-token redaction in errors and transcripts.
- [x] Follow-up assessment repairs implemented: an invalid explicit repository
      errors without Git fallback, ambiguous or null mutation responses report
      an uncertain outcome, rate-limited HTTP 403 replies classify as rate
      limiting, and reverse-direction ledger admission is covered.
- [x] Verification coverage added for App endpoint isolation with a second
      listener and competing credentials, including the failure path,
      process-boundary JWT redaction, and an empty configured `--message`
      value.
- [x] Live private-repository issue and thread reads, and a successful App
      resolution, observed with the tested grant; the fixture was retired.
- [x] Verified private review reads with `ReviewsQuery` and confirmed that
  `vk pr` displayed the expected review comment and diff hunk.
- [x] Rebased onto `62f87f7` and integrated the main `ResolutionApi` flow:
  personal `GitHubResolution` and App `AppResolution` adapters, shared
  `resolve_failure` wording, restored `ReplyUnavailable` default-build gate,
  App message refusal unchanged, and `missing resolveReviewThread` preserved
  for personal mutation payloads.
- [x] Repaired structured GraphQL error classification, added a `NOT_FOUND`
  repository-name regression, adopted shared `src/api_origin.rs` after removing
  duplicated origin validation, and reconciled users, design, developer,
  migration, and layout documentation.
- [x] Post-rebase gates passed on the integrated candidate: `make check-fmt`,
      `make markdownlint`, `make nixie`, `make lint` (clippy, rustdoc,
      Whitaker, yamllint, actionlint), `make typecheck`, `make test`,
      `make test-unstable-rest-resolve`, and `make test-workflow-contracts`.
- [ ] Push, hosted CI, CodeRabbit review, and assessment reconciliation
      pending.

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

The ExecPlan assessment on head `5b73905` found five defects: App response text
could reach errors and transcripts; a lost mutation response was not reported
as uncertain; repository segments were not validated before App requests; empty
or whitespace-only App `--message` values were accepted; and App reads had no
bounded retries. Each is addressed in code and covered by tests, with the plan
revision updated for the follow-up assessment. The assessment's verification
gaps for cross-command/watch admission, multi-page fork and fragment lookups,
and failed-response redaction now have process coverage; live GitHub
verification remains pending separate authorization.

The ExecPlan follow-up assessment on head `4e47bcb` (reply `8026876654`) found
three defects and one coverage gap: an invalid explicit repository fell back to
`FETCH_HEAD` or `origin`; ambiguous successful mutation responses and a null
`resolveReviewThread` payload were not uniformly uncertain; a rate-limited HTTP
403 was classified as a permission refusal; and the ledger tests lacked the
direction where commands exhaust the allowance before `vk watch`. Each is
addressed in code and covered by unit or process tests. The earlier findings
were confirmed repaired.

The ExecPlan follow-up assessment on head `37d2116` (reply `8028913220`)
confirmed those findings remain resolved and identified three verification
gaps: an App-mode process test must show that `GITHUB_GRAPHQL_URL` and
`GITHUB_API_URL` overrides with competing credentials cannot redirect App
requests to a second listener; secret assertions must include the minted App
JWT presented to the stub in successful and failed runs; and an empty configured
`--message` value needs the same before-request refusal coverage as CLI and
whitespace values. The new tests in `tests/app_auth_cli/endpoints.rs`,
`tests/app_auth_cli/redaction.rs`, and `tests/app_auth_cli/messages.rs` cover
those cases, with `assert_no_app_secrets` now capturing recorded JWTs. The
assessment also reiterated that live GitHub verification remains separately
authorized and unobserved.

The ExecPlan follow-up assessment on head `ab77851` (reply `8030823493`)
confirmed the three verification gaps were addressed and identified one further
failure-path test gap: the second-listener and competing-credential isolation
check exercised only a successful App request. The assessment requested an
App-failure case with both endpoint overrides pointing at the second listener,
asserting the App failure is reported and the second listener receives no
requests. `tests/app_auth_cli/endpoints.rs` now includes that failure-path test
alongside the success case, and the assessment again deferred live GitHub
verification to separate authorization.

Live verification established that a token with `pull_requests: write` and no
`contents: write` was refused for `resolveReviewThread`, while a new thread on
a second private draft resolved with `metadata: read`, `pull_requests: read`,
and `contents: write`. The user authorized the broader grant for this test. The
grant allows a holder of the App private key to mint a token that can change
repository contents; this risk is recorded in ADR 0012. Both drafts were closed
without merging. Their branches were deleted and the default branch remained
unchanged.

Post-rebase integration (2027-01-02) resolved the merge with target main's
`ResolutionApi` flow while preserving the App command support. The personal
path uses `GitHubResolution`; the App path uses `AppResolution` over
`AppCommand`'s metered `AppGraphql`. `run_resolve` now shares `resolve_failure`
wording across both paths, and the default build again rejects `--message` with
exit code 2 for the personal path. App-authenticated `--message` values are
still refused before any credential or request in every build. The resolution
transcript is opened before the GraphQL lookup and records metadata only for
App entries, as implemented by the shared `Transcript` helpers. Structured
GraphQL error classification now prefers explicit error types over message
text, with a regression for a `NOT_FOUND` repository name containing
`permission`. Full repository gates, publication, and fresh hosted review
remain to be completed for this candidate.
