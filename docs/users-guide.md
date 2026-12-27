# User's guide

This guide is for people and agents using `vk` to inspect GitHub pull request
review comments from a terminal. It covers the stable user-facing workflows and
links to deeper reference material where needed.

## Install `vk`

Install the pre-built Linux release artefact with `cargo-binstall`:

```bash
cargo binstall vk
```

Release archives are published for `x86_64-unknown-linux-gnu` and
`aarch64-unknown-linux-gnu`. Other targets can build from source:

```bash
cargo install --path .
```

## Authenticate with GitHub

`vk` uses the GitHub GraphQL API. Provide a token using one of these sources,
listed from highest to lowest precedence:

- `--github-token <TOKEN>`
- `VK_GITHUB_TOKEN`
- `GITHUB_TOKEN`
- `github_token` in the active configuration file

The token needs read access for pull request and issue data. Use `public_repo`
for public repositories or `repo` for private repositories. See the
[GitHub token guide](github-token.md) for token creation and storage details.

When GitHub limits a GraphQL read, `vk` retries only if the server supplies a
usable delay within its retry budget. Otherwise it reports whether the limit is
primary, secondary or unspecified and includes a known delay. `Retry-After`
applies to any limit; only a primary limit uses the reset timestamp. Wait for
that delay before repeating the command. A bad token produces an immediate
authentication error; a missing GraphQL resource reports HTTP 404 promptly.
Other HTTP 4xx errors, except HTTP 429, wait at most 250 ms for a completed
body. A stalled HTTP 429 body can use the remaining request deadline. If a
completed body contains GraphQL errors, `vk` reports their message and whether
partial data was discarded, without displaying the partial data. HTTP 403 uses
that window for a body-only rate-limit signal. If the body stalls, the error
reports incomplete classification and does not guess a retry. Completed HTTP
5xx responses with `Retry-After` also keep GraphQL errors and omit discarded
data from diagnostics and retry warnings. `vk reply` stops after a rate-limited
write and reports its retry delay. For a GraphQL read, HTTP 5xx with
`Retry-After` observes the same wait budget; an excessive wait is shown in the
error instead of triggering an early retry.

### Choose a trusted API destination

By default, `pr`, `issue`, and `resolve` use GitHub's GraphQL endpoint.
`GITHUB_GRAPHQL_URL` replaces the full URL. For the optional
`resolve --message` REST request, `GITHUB_API_URL` replaces the API base. These
overrides receive the personal token. Set them only in a trusted environment.
They do not change the destinations for `reply` or `watch`.

HTTPS endpoints may include GitHub Enterprise API paths. Reference parsing
still uses GitHub.com syntax. For local simulations, HTTP is accepted only with
a numeric loopback address such as `127.0.0.1` or `[::1]`. Replace remote HTTP
overrides with HTTPS and remove embedded credentials, queries, and fragments
before upgrading.

## Configure default values

Configuration is powered by `ortho_config`. The most common global option is
the default repository, which lets numeric pull request references resolve to
`owner/repo`:

```bash
vk --repo leynos/vk pr 191
```

The same value can be supplied through `VK_REPO` or a configuration file:

```toml
repo = "leynos/vk"
```

Set `VK_CONFIG_PATH` or pass `--config-path` to choose a specific configuration
file. The selected file supplies both global settings and each subcommand's
`[cmds.<name>]` section, and it replaces automatic file discovery; environment
and command-line values still take precedence. A non-empty selector must name a
readable file in an enabled format; `vk` reports a configuration error when the
file is missing, unreadable, or invalid, even when automatic discovery would
have found another file. Leave `VK_CONFIG_PATH` unset or empty to use automatic
discovery. An empty `--config-path=` is rejected because the option requires a
non-empty path. When automatic discovery finds no configuration file, `vk` uses
default values together with any environment and command-line values. An empty
TOML configuration file contributes no settings, so required command inputs,
such as a repository for a numeric pull request reference, must still come from
another source. A selected file containing malformed TOML produces a
configuration error. See the
[Ortho Config users' guide](https://github.com/leynos/ortho-config/blob/00d273c3bf3fa0b8009195c67be354df907c4a41/docs/users-guide.md)
for the full configuration model.

A file selected explicitly is still allowed to use `extends`. Because the
selected chain is merged declaratively, a `[cmds.<name>]` list in a parent and
a later list of the same key in the child are concatenated, parent first.
Automatic discovery keeps the upstream overlay behaviour, where the child
replaces the parent list. Environment and command-line lists replace either
form.

## Inspect pull request comments

Show unresolved review comments for a pull request:

```bash
vk pr https://github.com/leynos/vk/pull/191
```

When a default repository is configured, a pull request number is enough:

```bash
vk pr 191
```

Add file paths after the pull request reference to show comments for those
files only:

```bash
vk pr 191 src/main.rs docs/users-guide.md
```

Outdated review threads are hidden by default. Include them with
`--show-outdated` or `-o`:

```bash
vk pr 191 --show-outdated
```

The review summary shows the latest review from each author, read across every
page GitHub returns. Without a fragment, an empty filtered list makes `vk`
report the empty state and return before reading reviews. A missing
`#discussion_r<ID>` target instead exits with status 3. A pull request whose
threads are all resolved therefore shows no review summary, unless a fragment
selects one of its discussions. The summary is not the pull request's review
decision: GitHub keeps an earlier `CHANGES_REQUESTED` in force until that
author submits a later decisive review or the review is dismissed, so the
newest review can be `COMMENTED` while the decision is still
`CHANGES_REQUESTED`. `vk` does not fetch or display `reviewDecision`, so read
the per-author states together rather than treating the summary as a merge
recommendation.

## Inspect an issue

Show an issue from the configured repository by number:

```bash
vk issue 42
```

You can also provide a full GitHub issue URL:

```bash
vk issue https://github.com/leynos/vk/issues/42
```

If the repository does not exist, `vk issue` reports `repository not found`. If
the repository exists but the issue is absent, it reports `issue #N not found`,
where `N` is the requested number. Issue numbers must fit GraphQL's signed
32-bit `Int` range; an out-of-range number is rejected before the request is
sent.

## Focus on one discussion

Pass a GitHub discussion fragment to show one review thread:

```bash
vk pr 191#discussion_r123456789
```

A file filter selects a thread when a comment in its initial listing page
matches. Review-thread comments belong to one file; the initial page decides
selection if inconsistent API data gives a later comment a different path.

When a `#discussion_r<ID>` fragment is present, file filters are ignored and
both resolved and unresolved threads are searched. By default, an outdated
match prints a hint and exits successfully. With `--show-outdated` (`-o`), `vk`
displays the discussion.

**Migration for scripts.** A missing discussion now exits with status 3,
including when the pull request has no threads. Previously it exited with
status 0. An incomplete thread or comment list exits with status 1 because `vk`
cannot confirm that the discussion is absent. Scripts can use status 3 only for
a complete search that found no target.

## Resolve a review thread

Resolve a pull request review thread with:

```bash
vk resolve https://github.com/leynos/vk/pull/191#discussion_r123456789
```

The resolver first locates the thread through GitHub GraphQL. If no target is
found and a comment in that search has a null `fullDatabaseId`, the lookup is
incomplete and exits 1 without a mutation. A match elsewhere can still succeed.

Default builds reject `-m` and `--message` with exit code 2 before sending a
request. Use `vk reply` first and then `vk resolve`. Only builds with the
optional feature apply `--http-timeout` and `--connect-timeout` to the REST
reply. These options also apply to `vk reply`. Other commands reject explicit
timeout options with exit code 2. Remove them from shared command aliases and
global configuration and supply them only for REST writes. Watch and context do
not load global configuration.

When `vk` is built with the `unstable-rest-resolve` feature, `-m` or
`--message` posts a reply before resolving:

```bash
vk resolve https://github.com/leynos/vk/pull/191#discussion_r123456789 \
  --message "Addressed in the latest commit."
```

To find the thread, the resolver queries the pull request's `reviewThreads`
connection and scans the first 100 comments in each thread for the requested
`fullDatabaseId`. If a thread has more than 100 comments and no match is found,
the search is inconclusive and exits with status 1. A null thread or comment
node has the same exit status. Resolution is never attempted after an
incomplete lookup.

`--http-timeout SECS` sets the total deadline for the REST reply request,
including connection, request, and response handling; its default is 10 seconds.
`--connect-timeout SECS` sets the connection deadline; its default is 5
seconds. A 404 response from the reply endpoint emits a warning and continues
with GraphQL resolution. Any other non-2xx response or a timeout aborts before
GraphQL resolution, retaining the reply route and status or deadline details in
the diagnostic. If the reply succeeded but resolution could not be confirmed,
check the thread and retry resolution without `--message` to avoid a duplicate.

For `vk reply`, set the same request deadlines with `VK_HTTP_TIMEOUT` and
`VK_CONNECT_TIMEOUT` or the top-level `http_timeout` and `connect_timeout`
settings. Command-line options take precedence over the environment, which
takes precedence over the file. The overall reply deadline still applies.

The global `--transcript PATH` option, also configurable through
`VK_TRANSCRIPT`, records each completed GraphQL exchange made during resolution
as JSON Lines. Each entry contains the request payload and up to 500 characters
of the response body, with a trailing `...` appended when truncated; a
transport failure, including a response-body read failure after headers arrive,
produces no entry for that attempt. REST reply traffic is not included. The
transcript file is created or truncated before the GraphQL lookup starts, and
its entries contain request and response data that may include sensitive
repository content; protect the file accordingly. If the transcript cannot be
opened, `vk` emits a `WARN` event and continues without recording, matching the
other GraphQL commands. The default log filter shows errors only; set
`RUST_LOG=warn` (or a more specific filter) to see the warning.

### GraphQL networking limitations

The GraphQL client sends requests directly through Hyper and rustls. It does
not honour the `HTTP_PROXY` or `HTTPS_PROXY` environment variables, and it does
not follow redirects. Use an absolute, directly reachable GraphQL endpoint;
relative paths are rejected before sending. This deliberate transport boundary
is recorded in [ADR 001](adrs/adr-0001-github-api-client-modernisation.md) and
explained in the
[GraphQL transport migration guide](graphql-transport-migration-guide.md).

### Exit codes for review, issue, resolve and context

`pr`, `issue` and `resolve` use the same command failure classes. `context`
uses the same usage and operational codes, but makes no API request and has no
missing-target case. [Watch](#exit-codes) and `reply` have their own contracts.

| Code | Meaning for `pr`, `issue` and `resolve`                                  | Meaning for `context`          |
| ---- | ------------------------------------------------------------------------ | ------------------------------ |
| 0    | Success, including a complete empty review                               | Description written            |
| 1    | API, local Git, incomplete search, pagination or output failure          | Construction or output failure |
| 2    | Invalid reference or option, configuration error, or missing credentials | Invalid option                 |
| 3    | Repository, pull request, issue, branch or discussion confirmed missing  | Not used                       |

An omitted required GraphQL field is malformed data (exit 1), while an explicit
null resource can establish a missing target (exit 3). Null entries in a
discussion search prevent a confirmed miss (exit 1). A provider rejection of a
supplied token is an API failure (exit 1), not missing credentials.

**Migration for scripts.** Invalid references and configuration errors
previously exited 1 and now exit 2. An absent repository, pull request or issue
previously exited 1 and now exits 3 after a complete response. A missing
credential stays at 2. For `pr`, the missing-discussion change is described
[above](#focus-on-one-discussion). Do not interpret exit 3 as an incomplete
search or retry it as a transport failure.

## Reply to a comment (experimental)

`vk reply` posts one public, notifying reply from a dedicated account and
checks the stored comment. It leaves the thread open. Support for deleted users
and mannequins still awaits live verification. An unusable author cannot be
mentioned.

If the connection drops while reading a successful identity check, `vk reply`
reports `response_read_failed`. A response body exceeding one MiB at this step
reports `response_too_large`. A known refusal such as HTTP 403 takes precedence
over a failed read. In each case the command stops before posting.

Set up a [dedicated credential](github-token.md) and add this table to
`$XDG_CONFIG_HOME/vk/config.toml` or, when that variable is unset,
`$HOME/.config/vk/config.toml`. Replace the example login with the account that
manages the pull request.

```toml
[reply]
github_token_file = "~/.config/vk/reply-token"
lifecycle_login = "octocat"
```

To provision several dedicated reviewer accounts, list their private token
files instead and omit `github_token_file`. The example below assumes systemd's
`LoadCredential` supplies `CREDENTIALS_DIRECTORY`; outside systemd, replace the
`${CREDENTIALS_DIRECTORY}/` prefix with a `~/` path:

```toml
[reply]
github_token_files = [
  "${CREDENTIALS_DIRECTORY}/reply-reviewer-a",
  "${CREDENTIALS_DIRECTORY}/reply-reviewer-b",
]
lifecycle_login = "octocat"
```

On Unix, every token file and the default configuration file must have no group
or other permission bits; operator-created files can use `chmod 600`. A copy
supplied read-only by systemd's `LoadCredential` can inherit an access-control
list (ACL) whose mask appears in the group mode bits, which `vk` rejects as
over-permissive; copy that credential to an operator-owned `0600` file and
point the configuration at the copy instead. Refresh that copy whenever the
service rotates or reloads its credential, before the next invocation, so `vk`
does not keep using an old token. Each token file must contain a single token,
and the trimmed values must be distinct. Every pool member is checked,
including unselected files. Pool paths may be absolute, begin with `~/`, or
begin with `${CREDENTIALS_DIRECTORY}/` for a systemd `LoadCredential`
directory; that directory value must be absolute and the relative suffix must
not traverse parent directories, though leading `./` components are normalized
away. Other leading placeholders are rejected before any token file is opened.
Setting both credential keys is `conflicting_token_sources`, and an explicit
empty list is `empty_token_pool`; both are usage errors with exit 2. Repeated
paths or filenames are `duplicate_token_name`, repeated trimmed token values are
`duplicate_token_value`, and unreadable, over-permissive, empty or malformed
entries stop the command before any HTTP request.

A one-entry pool selects its sole file automatically. A larger pool requires
`--posting-credential NAME`, matching the final filename exactly and case
sensitively. Omitting it gives `credential_selection_required`, and an unknown
name or using the flag with `github_token_file` gives
`unknown_reply_credential`; both exit 2. The selector is a command-line option
only. Project configuration and `VK_CMDS_REPLY_*` environment preferences
cannot choose an account.

The posting login must differ from the lifecycle login. To use the
operating-system account's active GitHub CLI login instead, omit
`lifecycle_login` and set `trust_gh_lifecycle_account = true` only if that
login reliably identifies the lifecycle account. This requires an installed,
authenticated `gh`.

A selected project configuration can set `json`, `track`, `mention` and
`timeout` under `[cmds.reply]`. Environment preferences such as
`VK_CMDS_REPLY_TRACK` override those values, and command-line options take
precedence. Only the default host file controls credentials, the pool,
lifecycle policy and the API origin. Personal token and transcript flags are
rejected.

Preview the exact message first. A preview authenticates and reads the target.
It sends no comment. Human preview output includes `Posting as: @LOGIN`, and
JSON preview output adds a top-level `posting_login`. That login is verified
once and used for the whole invocation.

For `github_token_file` or a one-entry pool, no selector is needed:

```bash
vk reply 'https://github.com/OWNER/REPO/pull/123#issuecomment-456' -F answer.md \
  --dry-run
vk reply 'https://github.com/OWNER/REPO/pull/123#issuecomment-456' -F answer.md
vk reply '123#discussion_r789' --repo OWNER/REPO --json -F - <<'EOF_REPLY'
Fixed in `a1b2c3d`. The bound is now checked before the read.
EOF_REPLY
```

For a multi-entry pool, pass `--posting-credential` for both preview and
posting:

```bash
vk reply 'https://github.com/OWNER/REPO/pull/123#issuecomment-456' -F answer.md \
  --posting-credential reply-reviewer-a --dry-run
vk reply 'https://github.com/OWNER/REPO/pull/123#issuecomment-456' -F answer.md \
  --posting-credential reply-reviewer-a
```

The chosen credential is used for the target read, the single POST, read-back
and reconciliation. A refusal, rate limit or uncertain write never falls back
to another pool entry, and a copied body from another account cannot satisfy
reconciliation.

Use a GitHub pull request URL with either fragment or an issue URL with
`#issuecomment-ID`. A short reference can omit the number. Quote bare fragments
so the shell preserves the hash. Without `--repo`, short forms use Git's
`FETCH_HEAD`, then `origin`. If Git fails or the fetch record exceeds 1 MiB,
supply `--repo` or use a full URL. A supplied number must match the comment.
Use exactly one of `-m 'Short text'` (`--message`) and `-F PATH`
(`--body-file`). Only `-F -` reads stdin. A quoted here-document prevents shell
expansion. The body must be non-blank UTF-8 of at most 60,000 bytes without NUL
or reserved tracking markers. CRLF is normalized and trailing whitespace
removed.

A conversation reply mentions the author and links to the original comment. A
bot receives a request to quote the tracking ID. An inline reply goes to the
thread root. Use `--mention` to address the referenced inline author and
`--track` to request a visible tracking line on other replies. Otherwise a
hidden marker carries the ID. The command prints the URL and tracking ID. It
never waits for a response. The default deadline is 60 seconds, with a maximum
`--timeout 10m`.

Human mode warns if the posting account also wrote the target. The warning
follows the result and can be dropped on cancellation or deadline expiry. JSON
mode reports this in `target.author_is_reply_author`. By default the binary
collects no reply metrics. A diagnostic's `Run-ID` (`run_id` in JSON), when
available, identifies the invocation independently of the tracking ID.

Set `VK_REPLY_TRACE=1` for stage timings, attempt counts and the outcome on
stderr in human mode. This enables only the command's own events. JSON mode
always suppresses tracing, even with `RUST_LOG=trace`.

With `--json`, stdout contains one `vk.reply.result` with target, reply,
tracking, verification, duplicate status and request count, or one
`vk.reply.preview` with the composed message and `posting_login`. Failures
produce one `vk.reply.diagnostic` on stderr. Exit 0 indicates success, 1
rejection or other failure, 2 usage, 3 authentication, 4 unavailable target, 5
unverified outcome, 6 rate limit, 7 upstream failure, 8 timeout and 130
interruption.

The deadline includes delivery to stdout. If stdout fails or remains blocked,
`output_failed` on stderr includes the tracking ID and any verified reply URL.
Discard stdout on any non-zero exit. A stalled or broken stream may already
have accepted part of the document. Diagnostics are best effort. A blocked
stderr can lose diagnostics after 100 ms.

A refusal from GitHub remains `not_posted` even if the response body is
interrupted. A 201 response establishes `posted` immediately.

**Read `write_state` before retrying.** For `posted`, inspect the comment. For
`unknown`, inspect the discussion before retrying; allow time for the write to
land. For `not_posted`, correct the error first. Respect `retry_after_seconds`.
The command never retries a write and never switches to another pool credential
during an invocation. To check an earlier attempt, inspect the discussion
first, then reuse the same target, body and options with `--tracking-id UUID`;
use the original selector when it is still valid, or a different valid pool
selector if the original credential has expired. This recovery command is not
read-only: when the complete search finds no matching reply it posts with the
selected account, and a delayed earlier write can still land afterwards and
leave a duplicate, so wait for any in-flight write before running it. An exact
match in the right place returns `deduplicated: true` with its original author
even when the account changed; a conflicting or incomplete search stops the
write. If an accepted reply was returned but verification failed, inspect that
reply rather than posting again. Concurrent attempts can still race.

## Watch CI for a pull request

`vk watch` waits until the checks for one pull request revision finish, then
reports whether they passed:

```bash
vk watch https://github.com/leynos/vk/pull/191 --timeout 45m
```

Pull request numbers must be between 1 and 2,147,483,647. Watch rejects a
larger number before requesting an installation token. Workflow run IDs can
exceed this limit.

The command pins the head commit it first sees and observes that commit only.
It polls GitHub, and when every check has finished it reads the checks once
more before reporting, so a verdict is never based on a single read. If the
head moves, the watch stops with exit code 4 instead of following the new
commit; start a new watch for the new head.

`--follow-head` asks for the opposite: after a push, the watch discards what it
read for the old commit and starts again on the new one, and the verdict names
the head it is for. The deadline is not extended. `--follow-head` and
`--expect-head` cannot be combined.

A pull request can also change what it would merge into without its head
moving: it can be retargeted, or its base branch can move. If that happens
between the read that proposes a verdict and the read that confirms it, the
watch confirms again instead of reporting. It does the same when the checks
being judged, or the requirements that select them, differ between the two
reads, as they do when the base branch's required checks are edited during a
`--required` watch. The result records the base it was read against as
`target.base_ref` and `target.base_sha`.

By default the watch evaluates every check and commit status that GitHub
reports for the revision, and the result says `"selection": "all_observed"`.
That makes no claim about a required check that never reported. A check that
the pull request does not need in order to merge still fails this verdict. To
tell the two apart, each item carries GitHub's `required` marking, and
`counts.failed_required` says how many failed checks are required: `0` beside a
`failed` verdict means only optional checks failed, and the human summary says
so. The marking covers checks that reported; use `--required` for a verdict on
the required checks alone.

A verdict describes the checks of a revision, so a merged or closed pull
request whose checks have finished still gets one; `target.state` is `open`,
`closed`, or `merged`.

### Watch only the required checks

```sh
vk watch --required https://github.com/OWNER/REPO/pull/123
```

With `--required` the watch decides on the checks the base branch requires and
on nothing else. It reads the requirements from the rulesets that apply to the
branch and from classic branch protection, and reads them again before it
reports a verdict.

- A check that is not required cannot fail the watch, and is not listed.
- A required check that has not reported is pending, and is listed with
  `"kind": "expected"`. The watch waits for it until the deadline.
- When a check run and a commit status share a required name, both must pass.
- Only the latest check suite of a workflow counts, as on GitHub: a check that
  passed in an older suite is pending until the newer suite reports it.
- When the policy names the app that must report a check, a check run from
  another app is not counted. A commit status does not say which app set it, so
  a status with that name gives exit code 5 instead of a verdict.

The result says `"selection": "required"` and `"requirements_complete": true`.

`--required` needs the App to hold the `Administration: read` permission,
because GitHub shows classic branch protection to nothing less, and a branch
governed by rulesets alone cannot be told from one that also has it. A check
GitHub marks as required is counted even if no rule that was read names it. The
watch asks for that permission only when `--required` is given. It never
reports on all observed checks instead: a policy that cannot be established
whole ends the watch with exit code 5 and one of two codes.

Table: Diagnostics of `--required`.

| Code                       | Meaning                                                                                |
| -------------------------- | -------------------------------------------------------------------------------------- |
| `requirements_unavailable` | The rules or the branch protection could not be read; the message names the reason.    |
| `no_required_checks`       | Both were read and the base branch requires no checks. Omit `--required` to watch all. |

The reasons are `branch_protection_inaccessible`, `rules_inaccessible`,
`unsupported_rule` (a ruleset that requires whole workflows rather than named
checks), and `too_many_rules`.

### Watch a workflow run

The target may instead be one GitHub Actions workflow run:

```bash
vk watch https://github.com/leynos/vk/actions/runs/9876543210 --json
```

The watch is bound to the attempt the run is on when it is first read, and it
reports the conclusion GitHub gives that attempt. If the run is re-run, the
watch stops with exit code 4 and the code `attempt_superseded` instead of
following the new attempt. A re-run is seen by the next read of the run: one
that starts after the verification read is not seen. A URL ending in
`/attempts/N` requires attempt `N` to be the current one, and is superseded
otherwise.

The verdict follows the run, not its jobs: a job that the workflow allows to
fail is counted as failed although the run is satisfied. `counts` and
`check_items` describe the jobs of the attempt, with `kind` set to `job`, and
the human transcript lists them as `Jobs`. In place of the pull request fields
the result's `target` carries `"type": "workflow_run"`, `run_id` (a string),
`attempt`, `state` (the run's own state), and `head_sha`; there is no
`selection` field. A run with more than 1,000 jobs is refused with exit code 5.

`--required`, `--expect-head`, and `--follow-head` apply only to pull requests
and are usage errors for a run. A run watch needs the App to have read access
to metadata and Actions, and asks for no other permission.

### Set up the GitHub App

`vk watch` authenticates as a GitHub App installation and never uses a personal
token: `GITHUB_TOKEN`, `VK_GITHUB_TOKEN`, and the `github_token` configuration
key are ignored, and `--github-token` is refused. The App must be installed on
the repository with read access to metadata, contents, pull requests, checks,
and commit statuses, to Actions when workflow runs are watched, and to
administration when [required checks](#watch-only-the-required-checks) are
watched. Contents is what lets the App see the head commit of a private
repository; without it GitHub refuses the token and the watch exits 3. Set
`RUST_LOG=vk=debug` to see why a response could not be interpreted.

Create `~/.config/vk/watch-host.toml` (or
`$XDG_CONFIG_HOME/vk/watch-host.toml`):

```toml
app_id = 123456
```

The App's private key is read from `github-app.pem` in the same directory. The
key file must be readable by its owner only (`chmod 600`); `vk watch` refuses a
key that other users can read or write. A key that cannot be parsed or used to
sign ends the watch with exit code 3 and the code `signing_failed`, which names
the key rather than the repository access; a token GitHub refuses, or an
installation that cannot read the target, is `access_denied` instead.

Table: Keys of `watch-host.toml`.

| Key                 | Default                  | Meaning                                                                  |
| ------------------- | ------------------------ | ------------------------------------------------------------------------ |
| `app_id`            | required                 | The App ID or client ID.                                                 |
| `private_key_path`  | `github-app.pem`         | Key location; a relative path is resolved from the file's directory.     |
| `api_origin`        | `https://api.github.com` | Only GitHub.com, or an `http://` loopback address for tests, is allowed. |
| `poll_interval_min` | `60s`                    | Shortest pause between reads.                                            |
| `poll_interval_max` | `120s`                   | Longest pause between reads.                                             |
| `rest_reserve`      | `1500`                   | REST calls per hour that watches leave unspent.                          |
| `graphql_reserve`   | `1000`                   | GraphQL points per hour that watches leave unspent.                      |

These keys decide where a credential is created and sent, so they are read only
from this file. They cannot be set in `.vk.toml`, in a `[cmds.watch]` section,
or through `VK_CMDS_WATCH_*` variables, and the file may not use `extends`.
`VK_WATCH_HOST_CONFIG` names an alternative file, so whoever sets the
environment chooses the key: set it only where they are trusted to.

### Shared request allowance

Every watch on a host spends the same GitHub App allowance, so watches keep a
small ledger in `$XDG_STATE_HOME/vk/watch-ledger.json` (by default
`~/.local/state/vk/`). It holds counts and times only, never a credential or a
repository name. Through it, concurrent watches together leave the configured
reserve unspent, send at most four requests at once, and all honour a pause
that GitHub asked any one of them for.

A request the ledger does not admit is not sent. The watch waits and asks
again, and if the deadline arrives first it exits with code 8 and one of these
`last_observation.blocking` values: `quota_reserve` (reads resume when GitHub's
window resets), `rate_limit_cooldown`, `quota_busy`, or
`quota_ledger_unavailable`. A ledger that cannot be locked or parsed stops all
requests instead of allowing unmetered polling. To start again from GitHub's
next reply, stop every watch on the host, since the file holds their requests
in flight, and then delete it.

### Event streams

A watch of a pull request asks GitHub for an event stream, so that it reads the
pull request when something changes instead of on a timer. GitHub Event Streams
is a preview that an account must be enrolled in. The watch tells a person
which case applies on the second line of its transcript, and a program through
`transport` in the result and in the `started` record:

- `sse`: events are being heard, and the watch otherwise reads only every four
  to six minutes as a safety net.
- `hybrid`: events are being heard, but the revision has commit statuses,
  which no event announces, so the watch also reads at the polling interval.
- `poll`: there is no stream. The transcript says why, for example
  `Polling: event streams are not enabled for this account`.

An event is only a reason to read: no verdict is taken from what an event says.
A stream that drops is attached again with growing pauses of up to a minute,
and the watch polls meanwhile. A finding that the account is not enrolled is
kept for one hour beside the request ledger, so later watches do not ask again.
Subscriptions are shared by every watch of the same pull request and are left
to expire; the watch never deletes one.

`--transport poll` never asks for a stream. `--transport sse` requires one: if
GitHub refuses the subscription, the watch reads nothing and exits with code 5
and `transport_unavailable`, whose message names the reason. A workflow run is
always polled, and `--transport sse` is refused for one.

### Options

Table: Options of `vk watch`.

| Option               | Meaning                                                                               |
| -------------------- | ------------------------------------------------------------------------------------- |
| `--timeout DURATION` | Overall deadline, such as `90s`, `45m`, or `1h30m`; default `45m`, maximum `24h`.     |
| `--expect-head SHA`  | Stop with exit code 4 unless the pull request head is this full 40-character SHA.     |
| `--follow-head`      | Start again on each new head instead of stopping when the head moves.                 |
| `--required`         | Decide on the checks the base branch requires; pull requests only.                    |
| `--json`             | Write one result document to stdout, or one diagnostic document to stderr.            |
| `--stream`           | With `--json`, write progress records as JSON Lines before the result.                |
| `--limit N`          | Maximum checks listed in the output, from 1 to 200; default 50. Counts stay complete. |
| `--transport POLICY` | `auto` (default), `poll`, or `sse`; see [event streams](#event-streams).              |
| `--plain`            | No symbols or colour in the human transcript; it wins over `--color always`.          |
| `--color WHEN`       | `auto`, `always`, or `never`. `NO_COLOR` disables automatic colour.                   |
| `--no-input`         | Accepted for scripts; `vk watch` never prompts.                                       |

`timeout`, `transport`, `limit`, `plain`, and `color` may be set under
`[cmds.watch]` in the configuration file or through `VK_CMDS_WATCH_*`
variables. The target, `--expect-head`, `--follow-head`, `--required`, `--json`,
`--stream`, and `--no-input` are read from the command line only.

### Exit codes

Table: Exit codes of `vk watch`.

| Code | Class                     | Meaning                                                                      |
| ---- | ------------------------- | ---------------------------------------------------------------------------- |
| 0    | `satisfied`               | Every selected check finished with success, neutral, or skipped.             |
| 1    | `checks_failed`           | The observation completed and at least one check failed.                     |
| 2    | `usage`                   | Invalid target, options, or configuration, including host configuration.     |
| 3    | `authentication`          | The key, the App, or the installation cannot read the target.                |
| 4    | `superseded`              | The pull request head or the run attempt is not the pinned one.              |
| 5    | `observation_unavailable` | An unsupported capability, an unreadable policy, or an unclassifiable check. |
| 8    | `timeout`                 | The deadline expired; the diagnostic carries the last state seen.            |
| 130  | `interrupted`             | The watch was cancelled with Ctrl-C or `SIGTERM`.                            |

Exit code 1 is the only non-zero code that comes with a result. A pull request
with no checks is not treated as passing: the watch waits for checks to appear
until the deadline. When something reports on the test merge commit itself,
GitHub requires that commit's statuses, which the watch does not judge; it ends
with exit code 5 and the code `evidence_incomplete`.

### Machine output

With `--json`, a completed observation writes exactly one line to stdout and
nothing to stderr. The document is shown here across several lines for reading:

```json
{
  "schema_version": "1",
  "kind": "vk.watch.result",
  "target": {
    "type": "pull_request",
    "url": "https://github.com/leynos/vk/pull/191",
    "head_sha": "1111111111111111111111111111111111111111",
    "evaluated_sha": "1111111111111111111111111111111111111111",
    "base_ref": "main",
    "base_sha": "2222222222222222222222222222222222222222",
    "state": "open"
  },
  "selection": "all_observed",
  "verdict": "satisfied",
  "evidence_complete": true,
  "observed_at": "2026-12-11T01:02:03Z",
  "counts": {
    "satisfied": 7,
    "failed": 0,
    "pending": 0,
    "unknown": 0,
    "failed_required": 0
  },
  "check_items": {
    "total": 7,
    "returned": 7,
    "truncated": false,
    "items": []
  },
  "transport": "poll",
  "auth": {
    "kind": "app_installation",
    "app_id": "123456",
    "installation_id": "456"
  },
  "requests": {
    "rest": 2,
    "graphql": 3,
    "graphql_points": 3,
    "reconnects": 0
  },
  "exit_code": 0
}
```

The `items` array is shortened here; each item has `name`, `kind`, `state`,
and, when GitHub supplies them, `url`, `app`, and `required`. Failed checks are
listed first. A valid result document is not a passing verdict: read `verdict`
or the exit code.

Every other outcome writes nothing to stdout and exactly one diagnostic line to
stderr:

```json
{
  "schema_version": "1",
  "kind": "vk.watch.diagnostic",
  "class": "superseded",
  "code": "head_superseded",
  "exit_code": 4,
  "retryable": false,
  "message": "the pull request head is 2222222222222222222222222222222222222222, not the pinned revision 1111111111111111111111111111111111111111"
}
```

### Progress stream

`--json --stream` writes one JSON record per line to stdout while the watch
runs, and ends with the result document. `--stream` without `--json` is a usage
error.

```json
{"schema_version":"1","kind":"vk.watch.event","sequence":0,"observed_at":"2026-12-11T01:00:00Z","event":"started","target":{"type":"pull_request","url":"https://github.com/leynos/vk/pull/191"},"head_sha":"1111111111111111111111111111111111111111","transport":"poll"}
{"schema_version":"1","kind":"vk.watch.event","sequence":1,"observed_at":"2026-12-11T01:00:00Z","event":"snapshot","head_sha":"1111111111111111111111111111111111111111","counts":{"satisfied":6,"failed":0,"pending":1,"unknown":0},"check_changes":{"total":0,"returned":0,"truncated":false}}
{"schema_version":"1","kind":"vk.watch.event","sequence":2,"observed_at":"2026-12-11T01:02:03Z","event":"check_changed","check":{"name":"build","kind":"check_run"},"from":"pending","to":"success"}
```

Table: Records of the progress stream.

| `event`             | Written when                                                              | Fields                                                                                      |
| ------------------- | ------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `started`           | The watch is bound to a head.                                             | `target`, `head_sha`, `transport`, and `transport_reason` when polling for want of a stream |
| `transport_changed` | The stream was attached or lost after the watch started.                  | `transport`, and `reason` when polling for want of a stream                                 |
| `snapshot`          | A read is the first of its head, or found a check in a different state.   | `head_sha`, `counts`, `check_changes`                                                       |
| `check_changed`     | One check changed state between two reads; written before its `snapshot`. | `check`, `from`, `to`                                                                       |
| `head_changed`      | `--follow-head` started again on a new head.                              | `from`, `to`                                                                                |
| `deferred`          | A read failed or was incomplete and will be repeated.                     | `reason`                                                                                    |

Rules a consumer can rely on:

- Every record has `schema_version`, `kind`, `sequence`, and `observed_at`.
  `sequence` counts from zero without gaps, and the result document carries the
  next number.
- The watch is complete only when a record whose `kind` is `vk.watch.result`
  arrives; it is always the last line. If the watch ends any other way, the
  records already written remain valid, no result is written, and stderr
  carries one diagnostic document.
- Apart from `heartbeat`, a quiet watch writes nothing. `deferred` and
  `heartbeat` can precede `started`, which waits until the head is known.
- `from` is `null` for a check that is new, and `to` is `null` for one that
  is gone. At most `--limit` `check_changed` records are written per read;
  `check_changes` on the following `snapshot` says how many there were.
- `transport_reason` and `reason` are stable codes: `event_streams_not_enabled`,
  `subscription_limit`, `event_stream_forbidden`, `event_stream_not_found`,
  `subscription_ended`, `event_stream_protocol`, `event_stream_deferred`,
  `event_stream_disconnected`, and `event_stream_token_renewal`, which marks
  the stream being reopened with a renewed token.
- `heartbeat` is written when the stream has said nothing for five minutes,
  even before `started`, with `elapsed_seconds` since the watch began. It is
  checked whenever the watch wakes, so it can arrive a few minutes late; a
  stream silent for more than about fifteen minutes has probably hung. The
  human transcript prints `Still watching after Nm` on the same schedule.
- Ignore `event` values and fields that are not listed here; later releases
  add further records and `deferred` reasons.

This holds for failures before the watch starts too, such as an invalid option
or an unreadable configuration file. Without `--json`, progress and the final
summary are written to stdout as plain lines, and diagnostics to stderr. Log
events are kept off stderr under `--json` unless `RUST_LOG` is set.

## Describe the commands to an agent

`vk context --json` writes one JSON document that describes every command: its
operands and options, the output modes it supports, whether it prompts or
changes anything, and the exit classes it reports. Without `--json` the same
document is indented for reading. The command reads no configuration and makes
no request, so it works on a host that is not set up yet.

```bash
vk context --json
```

The document follows the OrthoConfig agent-context schema: `schema_version` is
`"1"` and `kind` is `vk.agent_context`. Each entry in `commands` has a `path`
such as `["vk", "watch"]`; the entry whose path is `["vk"]` lists the options
given before a subcommand. An input whose `long` is `null` is a positional
operand, such as the `target` of `watch`. Only `reply`, `watch` and `context`
declare JSON output; `pr`, `issue`, and `resolve` write for people and say so.
Ignore fields that are not described here, and use `schema_version`, not
`kind`, to detect a change of format.

## Troubleshoot terminal output

For `pr` and `issue`, a reader closing a pipe early ends output quietly and
successfully. Other output failures, including a full disk, cause a non-zero
exit. A pull request reference must resolve before the opening banner appears.

`vk` renders comments with terminal Markdown and uses emoji to make output
easier to scan. If these render as unexpected characters, use a UTF-8 locale:

```bash
export LANG=C.UTF-8
```

`vk` prints a warning when it detects a non-UTF-8 locale.

## Related reference

- [README](../README.md): concise overview and quick examples.
- [VK watch design](vk-watch-design.md): the full design for `vk watch`,
  including capabilities that are not implemented yet.
- [GitHub token guide](github-token.md): token creation and storage.
- [Ortho Config users' guide](https://github.com/leynos/ortho-config/blob/00d273c3bf3fa0b8009195c67be354df907c4a41/docs/users-guide.md):
  configuration discovery, merge precedence, and file formats.
- [VK design](vk-design.md): behaviour rationale and architecture.
