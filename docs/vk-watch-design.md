# VK watch: stand-alone CI observation

**Status:** implemented in part; paragraphs headed "As delivered" record where
the implementation differs, and §12 lists what remains  
**Date:** 11 December 2026  
**Audience:** VK implementors, reviewers, and host operators  
**Inspected VK revision:** `38e2328d556823c5d49b186205eae7fe892c060a`  
**Inspected OrthoConfig main revision:**
`1acf94fe99d2d6d0cff783b7c247ed256dd20cd9`

## 1. Decision

Implement `vk watch <PR-or-run-url>` as one foreground process per invocation.
Each process acquires a GitHub App installation token, opens its own eligible
event stream, reconciles GitHub state, renders changes, and exits with a
documented outcome. A small host-local quota ledger coordinates requests across
processes. The ledger has no worker process, listener, or elected leader.

The intended workload is many agents running as the same operating-system user
on one host, usually watching different pull requests. Sharing a PR observer
would do little for this workload: each distinct PR still needs observation.
Shared request admission addresses the resource that the agents actually share.

Use a dedicated, read-only **VK Watcher** GitHub App. Installation
authentication separates watcher traffic from the user's allowance; multiple
tokens for the same installation still consume that installation's allowance.
Token rotation therefore cannot serve as quota management.[^R4]

The command reports CI evidence for a named revision. It does not merge,
approve, rerun, cancel, reply, or certify that every merge requirement is met.
Transient token and subscription operations are its explicitly documented
remote housekeeping effects.

### Design invariants

- Every verdict identifies the target, commit or run attempt, selection policy,
  and observation time.
- Events invalidate observations; a reconciled snapshot determines a verdict.
- Missing, stale, inaccessible, or partially fetched evidence cannot become
  success.
- Authentication never falls through to an inherited personal token.
- All network work participates in explicit admission, accounting, and retry
  policy; no hidden watch loop sits underneath it.
- Machine framing does not depend on a terminal, locale, stdin, or agent
  detection.

## 2. Verified starting point

VK currently uses Rust, Tokio, OrthoConfig 0.12.0, typed GraphQL queries over
Hyper/rustls, and octocrab for REST resolution. Its public command enum contains
`pr`, `issue`, and `resolve`. The inspected source has no `watch`, standalone
`reply`, or machine-result contract. Existing authentication and mutation
behaviour remain separate from the new watcher.[^R1][^R2]

GitHub Event Streams currently requires waitlisted preview access on
GitHub.com. It accepts installation tokens and subscribes to one PR per
subscription. Installation access requires enablement on the installed account.
It has no native workflow-run subscription, commit-status event, or replay. The
documented subscription lifetime is 24 hours, with a ceiling of 100 active
subscriptions. These constraints make deployment capability checks
necessary.[^R3]

The useful events cover completed check suites, head changes, and PR state
changes. A suite event includes its conclusion, but several suites can belong
to one PR. Its conclusion is useful progress information and cannot establish
the aggregate result.[^R5]

The existing `gh event listen` provides useful prior art. Native implementation
inside VK gives the application control over authentication, admission,
attachment notification, output, and cancellation without parsing a child's
status messages. This is an application design choice, not a claim that `gh`
cannot stream.[^R5][^R6]

## 3. Public command contract

```text
vk watch <PR-URL|RUN-URL>
    [--required]
    [--expect-head <FULL-SHA> | --follow-head]
    [--transport <auto|sse|poll>]
    [--timeout <DURATION>]
    [--json [--stream]]
    [--no-input]
    [--limit <N>]
    [--plain] [--color <auto|always|never>]
```

Use canonical GitHub PR or Actions run URLs for the first release. Resolve
repository identity and run association through the API rather than branch-name
guessing. Parse and validate the URL before acquiring credentials. Return an
enumerating usage error for unsupported resource paths or option combinations.

```bash
# Human-facing observation of the current PR revision.
vk watch "$PR_URL" --timeout 45m

# Agent invocation bound to the commit it just pushed.
vk watch "$PR_URL" --required --expect-head "$HEAD_SHA" \
  --timeout 45m --json --no-input

# Explicit machine progress stream.
vk watch "$RUN_URL" --timeout 2h --json --stream

# Deliberately follow later pushes to a PR.
vk watch "$PR_URL" --required --follow-head --timeout 2h
```

| Option                  | Proposed behaviour                                                                                                                                              |
| ----------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Default PR selection    | Observe all discovered checks and statuses for the selected revision. Label the result `all_observed`, which makes no claim about undiscovered required checks. |
| `--required`            | Evaluate the complete applicable required-check set. PR targets only.                                                                                           |
| Default revision policy | Pin the PR head, or the run ID and current attempt, when observation starts.                                                                                    |
| `--expect-head SHA`     | Require that exact full PR head at startup and final verification. A mismatch returns `superseded`.                                                             |
| `--follow-head`         | Start a new observation generation after each PR head change. The original overall deadline remains fixed. Conflicts with `--expect-head`.                      |
| `--transport auto`      | Prefer an eligible event stream; fall back to admitted polling when streaming is unavailable.                                                                   |
| `--transport sse`       | Require stream capability. Reconciliation remains necessary for state outside event coverage.                                                                   |
| `--transport poll`      | Skip subscription and use the same bounded snapshot/reconciliation machinery.                                                                                   |
| `--timeout`             | Positive, finite duration; default 45 minutes; maximum 24 hours for v1. Covers authentication, quota pauses, reconnects, and final verification.                |
| `--json`                | One completed observation result, or one operational-error diagnostic. See §8.                                                                                  |
| `--json --stream`       | Explicit JSON Lines progress contract. `--stream` alone is invalid.                                                                                             |
| `--no-input`            | Accepted and always honoured. Watch is non-interactive by default.                                                                                              |
| `--limit`               | Display at most 50 check records by default, maximum 200. This limits presentation, never evidence collection.                                                  |

PR-specific selection and revision flags are invalid for run targets. A run
watch pins its initial attempt and returns `superseded` if a newer attempt is
seen at a read of the run record before the verdict; it never silently follows
a rerun. The verification read's run record is the last observation: the jobs
read after it, and the time before publication, are not covered.

### Human output

Print the target and revision, an initial summary, meaningful changes, and a
final result. Include links to failing checks and the age of the last snapshot.
Show transport degradation or a quota pause once when it changes.

The display should remain useful as an append-only transcript. Colour is an
optional aid; symbols and text carry the same information. A process may update
an elapsed-time indicator locally, but it must not fetch data merely to animate
the screen. V1 does not promise live job-step progress from suite-completion
events.

## 4. App registration and credentials

Register a private VK Watcher app, install it on the selected repositories, and
disable webhooks. Direct outbound streams need no public callback service. Keep
app installation separate from interactive user authorization.[^R3]

The candidate permission set is:

| Repository permission             | Purpose                                                                                  |
| --------------------------------- | ---------------------------------------------------------------------------------------- |
| Metadata: read                    | Repository identity and applicable rulesets.                                             |
| Pull requests: read               | Target identity, head, base, and PR state.                                               |
| Contents: read                    | The head commit, and so its checks, in a private repository.                             |
| Checks: read                      | Check suites and check runs.                                                             |
| Actions: read                     | Workflow runs, attempts, and focused job metadata.                                       |
| Commit statuses: read             | Legacy and external status contexts.                                                     |
| Administration: read, conditional | Read classic branch protection when the supported `--required` policy resolver needs it. |

The REST branch-rules endpoint needs Metadata: read, whereas classic branch
protection needs Administration: read. Do not silently interpret an
inaccessible classic policy as an empty policy. Register the additional read
permission when that capability is required; otherwise return
`requirements_unavailable` for a policy the application cannot
establish.[^R7][^R8]

As delivered: the App is identified by `app_id` in
`~/.config/vk/watch-host.toml` and by a private key at
`~/.config/vk/github-app.pem` unless that file names another path. A pull
request token is requested with Metadata, Contents, Pull requests, Checks, and
Commit statuses, all read, and Administration: read only under `--required`; a
workflow run target requests Metadata and Actions alone. A personal token is
refused. [ADR 003](adrs/adr-0003-watch-app-authentication.md) records the
decision. The projection has been exercised against a local stand-in for GitHub
only, so the probe below is still owed.

Prove the exact GraphQL projection with the proposed permissions before fixing
the registration contract. GitHub explicitly directs app developers to test
their GraphQL queries; equivalent REST permissions alone do not establish
GraphQL field access. Request an additional permission only when that probe
demonstrates the need.[^R9]

### One-shot token acquisition

The host supplies a fixed credential helper. VK sends a bounded request
containing the canonical repository and purpose over stdin; the helper returns
one captured JSON response containing the installation token, expiry, app and
installation identifiers, granted scope, and a non-secret credential
identifier. Mint a token for each invocation and keep it in that process's
memory; avoid a shared plaintext token cache.

The helper runs under a separate credential-owning account or an existing
secret-management mechanism. It reads the app key, applies an allowlist, mints
a repository-scoped token with the approved permissions, writes its response,
and exits. A tightly scoped, non-interactive privilege transition can launch
that fixed executable; no long-running token service is required.

Installation tokens support repository and permission narrowing and expire
after an hour. Refresh before expiry with jitter, then reopen the stream and
reconcile. Renewal does not reset the watch deadline or the quota ledger.[^R10]

The helper path, app identity, permitted repositories, and admission ceiling
belong to trusted host configuration. Project configuration can choose ordinary
watch preferences, but cannot select executable code for credential
acquisition, redirect authenticated requests, or increase the host budget.
Launch the helper with an argument vector, a controlled environment, bounded
output, and a finite timeout. Do not execute a configurable shell string.

Authenticated watch traffic uses a fixed, validated API origin. Treat URLs
inside events as hints: validate their origin and resource, or reconstruct the
endpoint from verified identifiers, before attaching credentials. Keep test
endpoint injection separate from production credential configuration.

Keeping a key outside worktrees avoids accidental commits. It does not isolate
the key from agents running as its owner: a same-UID `0600` file is still
readable by those agents. The separate credential owner provides the key
boundary. Short-lived tokens available to the shared agent account do not
provide isolation between those agents; the installation scope remains the
common authority boundary.

Watch must bypass VK's existing personal-token resolver. Inherited
`VK_GITHUB_TOKEN` or `GITHUB_TOKEN` values cannot become a fallback. An
explicit personal-token CLI argument conflicts with app-only watch
authentication and produces a clear error. Existing commands retain their
current identity rules.

## 5. Observation model

Use a pure reducer over typed inputs: target identity, snapshot, stream hint,
timer, credential refresh, admission decision, and cancellation. Network and
rendering adapters supply or consume these values; neither decides whether the
checks passed.

### Target and evidence identities

For a PR, retain the repository ID, PR number, head SHA, base identity,
evaluated commit SHA, and a generation counter. Head identity and evaluated
commit are separate because GitHub may evaluate the test merge commit. A base
change can invalidate the evaluated commit without changing the PR head.[^R11]

For a run, retain the repository ID, run ID, attempt, head SHA, check-suite ID,
and any verified current PR association. Use string representations for large
opaque IDs in JSON. All delayed responses carry the generation that requested
them; the reducer discards responses for an obsolete generation.

### Attach, then observe

1. Validate the input, acquire app credentials, and resolve immutable target
   identifiers. This preliminary read cannot establish terminal success.
2. For an eligible PR, create or obtain a subscription for the required event
   set, then attach the stream. Treat attachment as a distinct state.
3. After attachment, collect the initial authoritative snapshot. Keep ingesting
   events while the snapshot is in flight.
4. Coalesce hints into a dirty generation. If a relevant hint arrives during
   the snapshot, schedule another admitted reconciliation rather than clearing
   the dirty state accidentally.
5. On a terminal candidate, perform final reconciliation and an identity check,
   drain pending invalidations, and publish a result only for matching evidence.

Use these event types:

```text
com.github.pull_request.check_suite.status.changed.v1
com.github.pull_request.head.changed.v1
com.github.pull_request.state.changed.v1
```

The subscription API and CLI implementation provide the control endpoints,
idempotent create behaviour, and stream response checks. Isolate that preview
protocol in a small adapter so its changes do not alter the public VK output
schema.[^R12]

### A snapshot has an explicit completeness result

A PR projection needs current identity and both check-run and commit-status
information. A REST combined-status result alone does not cover Actions check
runs. Prefer one bounded, typed GraphQL projection for ordinary observations,
with targeted REST reads for run details and policy information. Record which
queries supplied the evidence.[^R9]

The initial implementation should support up to 1,000 internally collected
check records, with bounded pages and response sizes. Pagination, GraphQL
partial errors, permission failures, or a collection limit set evidence to
incomplete. A displayed list may be truncated after full evaluation; an
internally incomplete collection cannot produce a passing result.

An ordinary unchanged tick makes at most one lightweight status request. A
changed projection, event, scheduled full reconciliation, or terminal candidate
may require additional admitted requests. Do not describe a multi-page
reconciliation as one request. If a large projection needs several pages,
spread its work across admissions and expose its incomplete state until the
sweep finishes. The common one-page case is an optimization, not the
correctness contract.

### Mode and refresh policy

These timings are proposed initial values, subject to the host budget.

| Mode                                                                             | Wake-up and reconciliation policy                                                                                                    |
| -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| PR, stream covers observed checks                                                | Events trigger reconciliation; a jittered five-minute safety refresh catches gaps and policy/base changes.                           |
| PR, uncovered statuses or uncertain event coverage                               | Keep SSE and run one lightweight refresh every 60–120 seconds with jitter. Report `hybrid`.                                          |
| Eligible run associated with current PR head and suite                           | Use the PR stream as a hint; read and report only the pinned run/attempt.                                                            |
| Standalone, scheduled, ambiguous, or outdated run                                | Poll the pinned run every 60–120 seconds with jitter.                                                                                |
| Preview disabled, subscription capacity unavailable, or prolonged stream failure | In `auto`, explain the reason and use admitted polling. In `sse`, return a capability diagnostic when the requirement cannot be met. |

These intervals are minimum pacing targets. Quota admission or server backoff
may defer a read further, and the output must say so. Recheck uncovered-state
coverage after every full snapshot; do not permanently classify a repository as
event-complete because its first observed check happened to be Actions.

A run's PR association is necessary but insufficient for SSE eligibility.
Verify current head and check-suite association. When that PR advances, keep
the requested run identity and move its observation to polling.

### Reconnect and lifecycle

Use an incremental SSE parser with a proposed 64 KiB frame bound, bounded
buffering, and coalesced invalidation state. Heartbeat comments maintain
liveness without causing API reads. Use a 45-second idle watchdog, distinct
from the short request/connect timeout and overall watch deadline. The current
GitHub CLI implementation provides tested prior art for this separation.[^R13]

Apply jittered exponential reconnect backoff, initially capped at 60 seconds.
Honour a longer server `Retry-After`. Reset backoff only after actual stream
activity. After every reconnect, refresh state because disconnected intervals
cannot be reconstructed from event IDs. Inspect the documented stream-end
outcome; refresh an expired token once, recreate an expired subscription when
access is still valid, and stop repeating permanent permission errors.[^R3]

Cache a confirmed preview-disabled capability result for the installation in
host state, with a proposed one-hour expiry. Do not cache a generic `403` as
preview denial: permission and rate-limit failures require different handling.

As delivered: a stream that drops, or whose subscription expires, is reported
and polled around while the listener attaches again, under `--transport sse`
too; only a refusal that retrying cannot repair ends an `sse` watch. Workflow
runs are always polled: the mode that uses a pull request's stream as a hint
for a run is not built. No subscription is ever deleted.

A process owns its stream connection; an idempotent subscription response does
not prove exclusive ownership of the server subscription. The prototype must
establish ownership across separate installation tokens and refresh before
automatic deletion is enabled. Only delete when ownership is demonstrated;
otherwise retain the returned ID until expiry or explicit maintenance. Report
subscription capacity exhaustion and degrade safely rather than inventing a
cleanup right. Cleanup correctness is a rollout gate because passive expiry
alone may not sustain the estate's daily PR volume.

## 6. Terminal verdicts

The ordinary PR mode reports `all_observed`: all discovered, applicable checks
and statuses for the selected revision. It cannot promise that a future
workflow will never appear. An empty initial set remains pending until checks
appear or the deadline expires.

`--required` has a stronger contract. Discover the full applicable requirement
set, then match observations by context, kind, app identity, evaluated commit,
and latest applicable suite or attempt. Existing rows marked `isRequired`
corroborate that mapping; they cannot enumerate a required row that never
appeared.

GitHub accepts `success`, `neutral`, and `skipped` check conclusions for
required checks. Missing workflows remain pending. Check/status name
collisions, app binding, workflow trigger eligibility, and latest-suite
selection affect the answer. Encode those distinctions in fixtures against
GitHub's documented semantics rather than collapsing them into name-only
matching.[^R11]

| Observed condition                                                     | Required behaviour                                                                      |
| ---------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| Every selected requirement has eligible, complete, satisfying evidence | Candidate `satisfied`; perform final verification.                                      |
| Selected checks are all terminal and one or more fail                  | Candidate `failed`; verify identity and return the failed checks.                       |
| Required check missing or still pending                                | Continue waiting within the deadline.                                                   |
| Unknown upstream conclusion or unsupported policy semantics            | Return `observation_unavailable`, with a stable reason.                                 |
| Requirement discovery incomplete or inaccessible                       | Return `requirements_unavailable`; never downgrade silently to observed-only selection. |
| Complete discovery establishes no required checks                      | Return `no_required_checks` as a distinct non-success diagnostic.                       |
| Head changes in pinned mode                                            | Return `superseded`.                                                                    |
| Head changes with `--follow-head`                                      | Clear old evidence and start a new generation.                                          |
| Base changes without a head change                                     | Refresh the effective evaluation commit and applicable policy.                          |
| PR closes or merges while still unresolved                             | Report that state explicitly; closure or merge is not evidence of passing CI.           |
| Deadline expires during polling, backoff, or a quota pause             | Return `timeout`, including the last observation and blocking reason.                   |

Final verification re-reads identity and applicable requirements and completes
any missing pages. Treat a relevant change during verification as an
invalidation. Retain a small admission allowance for completion work rather
than spending the whole local allocation on progress.

As delivered: `--required` reads the rules that apply to the base branch and
its classic required status checks, and needs `Administration: read` for the
latter. An installation without that permission, a refusal of either read, or a
ruleset that requires whole workflows gives `requirements_unavailable`.
`isRequired` corroborates, as above: a check so marked is evidence under
`--required` whether or not a requirement that was read names it, and under
`all_observed` it is reported per item and as `counts.failed_required`, without
changing the verdict. `target.state` reports an open, closed, or merged pull
request. A requirement bound to an app is answered only by a check run from
that app; a commit status of that name cannot be attributed, so it is reported
as unknown and ends the watch without a verdict. The "strict" (up-to-date
branch) setting is a merge condition, not a check, and is not evaluated.

GitHub does not provide a transaction spanning this observation and a later
merge. The result therefore means “this selection satisfied its policy for
these identifiers at this observation time”. A later merge operation must
validate its own expected head and merge conditions. Merge-group readiness is
outside v1; a PR result must not stand in for merge-queue evidence.

## 7. Shared quota without a daemon

Store a small JSON ledger under the user's host state directory, outside
worktrees. Serialize updates with a separate advisory lock file and replace the
data file atomically. Hold the lock only for local admission/state updates,
never for network calls or sleeps. Follow VK's existing capability-based file
access conventions.[^R1]

Key admission by API host, app ID, installation ID, and resource family.
Neither PID, repository, PR, nor token value identifies a separate GitHub
allowance. Keep REST and GraphQL accounting separate: GraphQL charges points
and exposes query cost.[^R4][^R14]

The ledger records observed limits/reset times, conservative remaining budget,
reserved cost for in-flight work, the next pacing opportunity, server
cooldowns, and bounded process leases. It contains no credential material.

Admission, settlement, and Event Streams capability reads and writes dispatch
their owned file operations to Tokio's blocking pool. Await settlement before
the API client returns a response, and await a recorded stream refusal before
the listener resumes. The advisory lock still covers one synchronous
read-modify-write; its 50 short retry attempts are bounded and never sleep on
an async executor thread. Cancelling a caller after dispatch does not cancel
its blocking worker. A reservation it wrote remains charged until settled or
until its lease expires as spent. After an admission worker returns, check the
lease against the current time. If the lease cannot cover the full request
deadline, keep it charged and use the bounded busy retry before sending. Lease
IDs use random UUIDs because process IDs can repeat across containers sharing
one state directory.

The ledger coordinates cooperating VK processes. Because agents share its
operating-system user, it is not a security boundary against a process that
ignores or edits it.

Each REST request reserves one unit. For the single watch rollup operation, the
ledger reserves the latest reported point cost in that account's GraphQL
bucket, initially one point. A successful stream opening contributes its
response headers before the body is consumed. A known deferral deadline is
reported as an absolute UTC timestamp in `retry_after` on timeout. After the
response, it records request counts and the server's rate headers; GraphQL
reconciles reserved cost against actual query cost. Bound concurrent short
requests, initially to four per installation per host. An uncertain reservation
after a crash remains charged until it can be safely retired.

The latest GraphQL cost estimate survives quota-window resets and responses
that omit a usable reset time. Keep up to 64 idle estimates in ledger key
order, in addition to all active balances, leases and cooldowns. Reject a write
that would exceed the reader's size limit before replacing the ledger. A probe
that expires without a known balance pays its full reported cost when a balance
becomes available before settlement. For a known balance, settlement charges
only the difference above an estimate actually charged at expiry. A reset
clears the old balance. Live leases still count towards concurrency and reserve
limits until settlement or expiry. A lost response costs the reserved estimate.
The ledger carries uncertain charges forward until the first balance arrives.
It records up to 64 expiry charges per bucket by lease ID, evicting the
lexicographically first ID when full. A very late response after eviction may
be charged in full. Resetting the balance clears these records. A late response
without a usable remaining header pays its full reported cost, or its admitted
cost when the report omits cost, if the prior estimate was charged against an
earlier balance or reset window. The sending process retains the admitted cost
after a local ledger reset; the ledger format does not change. An estimate paid
by the old window cannot offset a partial response that first names a newer
reset; its cost stays pending until that window reports a balance. The
`LeaseReceipt` is internal to budget settlement and is constructed from the
sending process's reservation by the file adapter. Admission and ledger
persistence continue to use `Lease`. A rate-limited read or installation token
exchange carries its cooldown into timeout diagnostics, using a 60-second local
pause when GitHub gives no usable delay. The checks-page specification and
policy branch are local inputs to one operation each, not shared ports or
persistence formats.

Use conservative low-water observations within a reset window. Do not increase
available capacity merely because a later response reports a larger remaining
count. GitHub notes that response counts can vary across processing regions, so
the ledger is a cooperative admission mechanism, not an exact remote
transaction counter. Honour primary resets and secondary cooldowns
separately.[^R4]

Apply the same accounting to startup, subscription control, reconnect
reconciliation, final checks, and diagnostics. The credential helper accounts
for its own authentication calls in the appropriate family; do not pretend
JWT-authenticated minting necessarily uses the installation's core bucket.

### Proposed initial policy

- Preserve 1,500 REST calls as the background reserve, matching #339's policy.
  Give GraphQL a separately named reserve in points.
- Stop admitting routine reads when the conservative remaining allowance
  reaches the configured reserve or the host allocation is exhausted.
- Space admissions and randomize startup, polling, token renewal, and reset
  recovery. A host-wide limit must not produce a reset-time herd.
- Share a reported cooldown across local processes using the same allowance.
- Perform at most one admitted bootstrap/probe when budget state is unknown;
  do not query `/rate_limit` on every tick.
- If the ledger cannot be locked or parsed, defer background reads and report
  why. Never fall back to unrestricted per-process polling.
- Fetch job details or annotations on a relevant change or failure when
  useful, subject to separate bounded admission. V1 can usually show check
  links without fetching logs.

As implemented, `rest_reserve` and `graphql_reserve` in `watch-host.toml` name
the two reserves, and a deferred request is retried on the next polling tick.
The lock is a kernel advisory lock, taken with `fd-lock` on a file `cap_std`
opens and never removes, so a process that dies holding it releases it. Two
parts of this policy are not built yet: there is no pacing slot beyond the
jittered polling interval and the single probe, and no division of the
allowance between hosts that share an App.

For 60 watchers, the arithmetic shows why per-request efficiency matters:

| Behaviour                       | Status HTTP requests per hour |
| ------------------------------- | ----------------------------: |
| One request every 90 seconds    | 2,400                         |
| Three requests every 90 seconds | 7,200                         |
| One five-minute safety refresh  | 720                           |

These are cadence calculations, not measurements or claims about GraphQL point
cost. Subscription control, event-triggered reads, and final verification add
work. The app changes the quota owner; it does not make repeated reads free.

### More than one host

Ibara and Rohga still share an installation allowance if they use the same app
installation. Separate local files cannot enforce a strict global reserve.

For a stand-alone first deployment, assign conservative fixed allocations to
the hosts whose sum fits below the installation allowance minus reserve and
headroom. Apply them to the provider reset window and retain each host's
response-header stop rule. Unused allocation may remain unused. Record these
allocations in the host configuration and count all cooperating VK traffic.

This bounds the participating watchers' own planned consumption. It does not
guarantee an exact account-wide threshold in the presence of other clients,
clock/reset ambiguity, or stale remote counters. If strict cross-host admission
becomes necessary, it requires shared coordination or separately administered
quota domains. That requirement should not be concealed inside a file-cache
claim or a token-rotation scheme.

The documented subscription ceiling also does not establish how many long-lived
streams the installation can safely sustain. Verify how the stream load
interacts with GitHub's general concurrent-request limits before rolling out at
the intended host concurrency.[^R3][^R4]

## Consistency across watch adapters

The quota ledger returns the same deferral and reason that admission exposes.
Only the file adapter translates a rate report into a ledger observation,
because it has the clock needed to resolve a relative cooldown. Token renewal
owns the credential cell. Session provenance reads only its installation ID.

The three output renderers share a bounded window over the items in display
order. The window limits presentation only. It never limits the evidence used
for a verdict. The command context publishes both verdict classes and each
diagnostic class. Local request construction failures preserve the existing
machine code and exit class, with a message explaining that no request could be
built.

## 8. Agent-native machine interface

Follow OrthoConfig's canonical `--json`, `--no-input`, and `context --json`
conventions. Generate command context and human reference material from the
same command metadata. Mark watch non-interactive and domain-read-only, with
explicit housekeeping effects in the documentation. Advertise the actual
positional argument, enum values, defaults, output support, and named exit
classes.[^R15]

### Framing

| Invocation/outcome                       | stdout                                                   | stderr                                         |
| ---------------------------------------- | -------------------------------------------------------- | ---------------------------------------------- |
| `--json`, completed observation          | Exactly one VK result document and newline               | Empty                                          |
| `--json`, operational failure            | Empty                                                    | Exactly one VK diagnostic document and newline |
| `--json --stream`, completed observation | Bounded JSONL records, ending in one result record       | Empty                                          |
| `--json --stream`, operational failure   | Already emitted records remain valid; no terminal result | Exactly one VK diagnostic document and newline |

A completed observation with failed CI returns a result document and exit 1.
This is an explicit predicate-result exception: the observer completed its
work, but the selected checks failed. It is not an authentication, transport,
usage, or evidence-completeness failure. Consumers must not equate a valid JSON
document with a passing verdict.

The JSONL record vocabulary is `started`, `snapshot`, `check_changed`,
`head_changed`, `transport_changed`, `deferred`, and `result`. Each record has
an invocation-local sequence and observation timestamp. Raw GitHub events are
not the public VK event schema. Coalesce repeated hints and state changes; a
quiet stream need not emit artificial keepalives to the agent.

Only `verdict: satisfied` and `verdict: failed` produce completed result
documents. Superseded targets, timeouts, incomplete evidence, and other
operational failures use diagnostic framing.

Recoverable retries and quota pauses become data in streaming mode and final
provenance in single-result mode. They cannot write prose to either machine
stream. Capture helper output, suppress renderer progress and colour, and
sanitize external names/control characters before human display. Tokens, app
keys, helper responses, and authenticated HTTP payloads must not appear in
diagnostics or transcript output.

### Proposed VK result schema

The identifiers and counts below are illustrative. This is VK's application
schema, independently versioned from OrthoConfig's agent-context schema.

```json
{
  "schema_version": "1",
  "kind": "vk.watch.result",
  "target": {
    "type": "pull_request",
    "url": "https://github.com/OWNER/REPO/pull/123",
    "head_sha": "1111111111111111111111111111111111111111",
    "evaluated_sha": "2222222222222222222222222222222222222222"
  },
  "selection": "required",
  "verdict": "satisfied",
  "evidence_complete": true,
  "requirements_complete": true,
  "observed_at": "2026-12-11T01:02:03Z",
  "counts": {"satisfied": 7, "failed": 0, "pending": 0, "unknown": 0},
  "transport": "hybrid",
  "auth": {"kind": "app_installation", "app_id": "123", "installation_id": "456"},
  "requests": {"rest": 8, "graphql": 4, "graphql_points": 4, "reconnects": 0},
  "exit_code": 0
}
```

Run results carry run ID and attempt instead of PR selection fields. A bounded
`check_items` projection, when present, includes `total`, `returned`, and
`truncated`. These counts refer to output; `evidence_complete` refers to the
internal collection. Diagnostics carry `class`, stable `code`, `exit_code`,
`retryable`, safe details, and `retry_after` when applicable. Invalid
closed-set values enumerate accepted choices without echoing credentials or
arbitrary external payloads.

The result's actual `transport` values are `sse`, `hybrid`, and `poll`. They
differ deliberately from the requested policy `auto`, `sse`, or `poll`: `auto`
selects a policy, while `hybrid` reports SSE plus the faster refresh needed for
uncovered state. Record the requested policy separately when useful.

Readers ignore unknown optional fields but treat unknown verdicts as
non-success. Version changes identify breaking schema changes. A streamed
observation is complete only when a valid terminal result arrives.

### Exit mapping

These codes belong to `watch`; they do not renumber existing VK commands.

| Code | Class                     | Meaning                                                                                          |
| ---- | ------------------------- | ------------------------------------------------------------------------------------------------ |
| 0    | `satisfied`               | Complete evidence satisfies the selected CI policy.                                              |
| 1    | `checks_failed`           | Complete observation has a negative CI verdict.                                                  |
| 2    | `usage`                   | Invalid target, options, or configuration.                                                       |
| 3    | `authentication`          | Credentials or required resource access unavailable.                                             |
| 4    | `superseded`              | The pinned head or run attempt changed.                                                          |
| 5    | `observation_unavailable` | Unsupported capability, incomplete policy, closed unresolved target, or unclassifiable evidence. |
| 8    | `timeout`                 | Overall deadline expired; include the last state and blocking reason.                            |
| 130  | `interrupted`             | The caller cancelled observation.                                                                |

Missing policy-discovery permission uses code 5 with
`requirements_unavailable`; inability to read the target itself uses code 3.
Usage/configuration failures must use machine framing when `--json` was
requested, including failures before ordinary command dispatch. Implement this
with non-exiting argument parsing and a small, grammar-aware early output-mode
decision. It must distinguish the real `--json` option from another option's
value and respect `--`; a substring scan of argv is insufficient.

On a broken output pipe, cancel remote work promptly. Clean stream termination
or a missing result never establishes success; a forcibly killed process cannot
promise a final diagnostic. No detached observation survives process exit.

## 9. Configuration and OrthoConfig adoption

Use VK's existing selected-subcommand adapter and `[cmds.watch]` placement. Do
not introduce a competing configuration loader. Ordinary preference precedence
remains CLI over environment over selected file layers.[^R16]

```toml
[cmds.watch]
timeout = "45m"
transport = "auto"
required = false
follow_head = false
limit = 50
```

Credential-provider and host-budget configuration form a separate trust
boundary, not another low-priority preference layer. No mutable “active
identity” or `gh auth switch` is required. Each invocation resolves its own
credentials without changing another agent's authentication state.

OrthoConfig 0.12.0 already supplies behaviour, renderer, output-capability, and
named-exit metadata. Its design still lists JSON framing, numeric exit
mappings, bounded-list metadata, and provider provenance as planned contracts.
Implement the actual VK runtime behaviour locally and document the temporary
metadata boundary against roadmap 7.2.4–7.2.7. Do not invent reusable
OrthoConfig APIs.[^R15][^R17]

Accurate positional metadata has landed on OrthoConfig main but is absent from
the released 0.12.0 roadmap. Adopt a published release containing the 12.2
positional work before claiming generated `watch <target>` context is complete.
If an interim adapter is unavoidable, keep it explicitly scoped and tracked;
never describe the positional operand as an invented `--target` flag.[^R17]

`vk context --json` must describe the command tree honestly: existing commands
cannot acquire a machine-output claim by inheritance from watch. Use compiled
metadata checks and runtime contract tests; the current bridge-free policy
check alone cannot prove the command's behaviour.[^R15]

As delivered: the stream also has a `heartbeat` record after five minutes of
silence. §8 does not require keepalives; the first live trial asked for one so
that a supervisor can tell a long wait from a hung process.

As delivered: `vk context` is the interim adapter. It takes each command's
inputs from the built `clap` grammar, so the target is an input with no flag
name, and its claims from the metadata declared on the argument struct. A
command with no declaration cannot be described, and one that declares no
output is given none. Tests compare the document with the parser, with the exit
classes the runtime uses, and with the executable's own help.

## 10. Implementation fit

Add `Commands::Watch(WatchArgs)` and a small `run_watch` composition entry
point. Keep the implementation in a feature-owned `src/watch/` tree, with
focused modules for target resolution, authentication, streaming, snapshots,
state reduction, budgets, and output. Join `WatchArgs` to the existing
subcommand merge adapter. Keep files small and defer a general observer
framework until there is demonstrated reuse.[^R1][^R16]

Reuse Hyper/rustls for SSE and existing typed GraphQL generation for snapshots.
Retain octocrab for suitable REST calls, with a header-preserving adapter where
needed. The accepted client-modernization ADR deliberately removed reqwest;
adding it solely for an SSE convenience wrapper needs a separate
justification.[^R2]

The current GraphQL transport collects the body under a whole-request timeout
and returns a header-free wrapper. SSE needs a separate streaming path; short
watch requests need typed quota and retry headers. Watch owns retries so that
budget accounting sees every attempt. Do not place an automatically retrying
client beneath its admission policy.[^R18]

Extend the existing tests with injected clocks, jitter sources, token
providers, HTTP transports, and state directories. Redact the new credential
type's `Debug` implementation. Shutdown cancels timers, streaming, pending
requests, and helper subprocesses, then releases local state.

## 11. Acceptance criteria

The first integration exercise uses different PRs because that matches the
deployment. Duplicate observers receive a smaller lifecycle test; they do not
dictate the architecture.

| Test                    | Evidence required                                                                                                                                                                 |
| ----------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| App capability probe    | With proposed permissions, create/attach a subscription, fetch the exact projection, discover policy, renew the token, and recover. Record any missing permissions.               |
| Distinct-PR concurrency | Exercise 30 and then 60 independent watchers sharing one host user and installation. Verify aggregate admission, request counts, memory, and completion detection.                |
| Subscription ownership  | Establish behaviour for separate tokens, refresh, reused subscriptions, cleanup, and capacity. No watcher may silently lose trustworthy evidence because another exits.           |
| Initial/reconnect races | Events during snapshot, disconnected intervals, and stale responses cannot produce stale success.                                                                                 |
| Revision identity       | Head change, base-only change, stale merge commit, and run rerun produce the documented generation behaviour.                                                                     |
| Check semantics         | Cover missing checks, mixed statuses/Actions, skipped/neutral, app binding, name collisions, latest suites, and unsupported merge-group evaluation.                               |
| Projection completeness | A failing check on a later page, partial GraphQL error, or insufficient policy access cannot yield success.                                                                       |
| Fallback cost           | An unchanged tick performs at most one lightweight status read, with no automatic job/annotation/review fan-out. Every additional reconciliation request is visible and admitted. |
| Quota boundary          | Concurrent processes cannot spend the same local reservation; crashes retain uncertain charges; resets, corrupt state, and `Retry-After` do not create a herd.                    |
| Multi-host model        | Static allocations bound participating traffic; demonstrate and document that unrelated clients remain outside that guarantee.                                                    |
| Output contract         | Parse/config/runtime failures, negative CI, JSONL partial output, closed stdin, non-TTY output, secret redaction, and broken pipes obey the declared contract.                    |
| Discovery drift         | Generated help/context matches actual clap operands, options, enum values, and per-command output claims.                                                                         |

Use real GitHub only for the narrow capability and capacity probes. Scripted
HTTP fixtures and fake clocks should establish race, rate, and failure
semantics deterministically. Measure before/after request counts by API family
and time from GitHub completion to reported result; no performance result is
claimed by this proposal.

The watch HTTP fake owns separate queued answers for collected replies and
opened streams. Its shared request helper records and consumes an answer when
the future is polled. Only the fake's `send` and `open` adapters call this
helper; production transport and quota policy remain in their own components.

## 12. Delivery sequence and relationship to #339

1. **Prove the provider contract.** Confirm app preview enablement, permissions,
   required-policy visibility, subscription ownership, token renewal, and
   intended stream concurrency.
2. **Ship the agent contract and snapshot reducer.** Add argument metadata,
   context, machine rendering, revision identity, complete snapshots, and a
   bounded polling adapter. This establishes a working fallback early.
3. **Add the native event adapter and host admission.** Integrate reconnect,
   lifecycle, cancellation, capability caching, and aggregate quota tests.
4. **Enable required mode after its policy tests pass.** If complete policy
   discovery is unavailable, ship observed-only watch with an explicit refusal
   for `--required`, rather than weakening the flag's meaning.
5. **Roll out through agent-helper-scripts.** Replace fallback snippets and
   measure the estate's actual request volume before widening the rollout.

As delivered: steps 2 to 4 are implemented and tested against a local stand-in
for GitHub. Step 1 is still owed, because the implementing agent may not read
the App's key: the first run against GitHub is the operator's. Also not built
are a pacing slot beyond the jittered poll interval, static allocation between
hosts (§7), event streams for workflow run targets, which always poll, and
deletion of subscriptions, which are left to expire. Step 5 has not started.

Issue #339 currently requires shared per-PR observers and strict cross-host
reserve admission as well as bounded fallback. This proposal preserves the
fallback cadence, evidence discipline, accounting, and reserve intent, but
changes those two architectural requirements. Amend them explicitly when this
design is accepted: per-PR sharing becomes optional, and cross-host global
admission becomes either a separately implemented requirement or an honestly
bounded static-allocation policy.[^R19]

The agent-helper-scripts integration should invoke VK once for a target and
consume its documented result. It should not wrap a failed watch in an
unbounded retry loop or silently start a faster personal-token poller.

## 13. Open provider questions

Three points require live evidence before rollout:

1. Which exact GraphQL and policy-discovery queries work with the chosen app
   permissions, including fork PRs and mixed classic/ruleset protection?
2. How do subscription identity, ownership, and deletion behave across
   separately minted installation tokens and renewal?
3. How do long-lived streams interact with the installation's practical
   concurrency limits at 30–60 distinct PRs?

These are bounded prototype questions. They do not require a daemon, webhook
receiver, event relay, or shared PR-observer service.

## References

[^R1]: [VK manifest](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/Cargo.toml);
    [main](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/src/main.rs);
    [repository instructions](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/AGENTS.md);
    [repository layout](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/docs/repository-layout.md).
[^R2]: [VK ADR 001: GitHub API client modernization](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/docs/adrs/adr-0001-github-api-client-modernisation.md).
[^R3]: [Using GitHub Event Streams](https://docs.github.com/en/integrations/how-tos/using-github-event-streams).
[^R4]: [GitHub REST rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api).
[^R5]: [GitHub CLI event listener manual](https://cli.github.com/manual/gh_event_listen).
[^R6]: [GitHub announcement of event commands](https://blog.github.com/changelog/2026-11-18-wait-for-pull-request-events-with-github-cli/).
[^R7]: [REST rules: rules applicable to a branch](https://docs.github.com/en/rest/repos/rules#get-rules-for-a-branch).
[^R8]: [REST classic branch protection](https://docs.github.com/en/rest/branches/branch-protection#get-branch-protection).
[^R9]: [Choosing permissions for a GitHub App](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/choosing-permissions-for-a-github-app);
    [Actions runs](https://docs.github.com/en/rest/actions/workflow-runs);
    [check runs](https://docs.github.com/en/rest/checks/runs);
    [commit statuses](https://docs.github.com/en/rest/commits/statuses);
    [PRs](https://docs.github.com/en/rest/pulls/pulls).
[^R10]: [Authenticating as an app installation](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/authenticating-as-a-github-app-installation).
[^R11]: [Troubleshooting required status checks](https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-required-status-checks).
[^R12]: [GitHub CLI event API client](https://github.com/cli/cli/blob/trunk/pkg/cmd/event/client/client.go).
[^R13]: [GitHub CLI listener implementation](https://github.com/cli/cli/blob/trunk/pkg/cmd/event/listen/listen.go).
[^R14]: [GraphQL rate and query limits](https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api).
[^R15]: [OrthoConfig agent-native CLI design](https://github.com/leynos/ortho-config/blob/1acf94fe99d2d6d0cff783b7c247ed256dd20cd9/docs/agent-native-cli-design.md).
[^R16]: [VK configuration adapter](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/src/config_loader.rs)
    and
    [subcommand adapter](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/src/config_loader/subcommand.rs).
[^R17]: [OrthoConfig released 0.12.0 roadmap](https://github.com/leynos/ortho-config/blob/v0.12.0/docs/roadmap.md)
    and
    [inspected main roadmap](https://github.com/leynos/ortho-config/blob/1acf94fe99d2d6d0cff783b7c247ed256dd20cd9/docs/roadmap.md).
[^R18]: [VK transport](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/src/api/client/transport.rs)
    and
    [response wrapper](https://github.com/leynos/vk/blob/38e2328d556823c5d49b186205eae7fe892c060a/src/api/client/http.rs).
[^R19]: [agent-helper-scripts #339](https://github.com/leynos/agent-helper-scripts/issues/339).
