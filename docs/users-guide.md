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

`vk pr`, `vk issue`, and `vk resolve` use a GitHub App installation token when
the host has a configured App (`watch-host.toml`; see
[Set up the GitHub App](#set-up-the-github-app)). The token covers one
repository and the permissions listed for that command. If no App is
configured, or an invocation supplies a non-empty `--github-token`, they use a
personal token from one of these sources, listed from highest to lowest
precedence:

- `--github-token <TOKEN>`
- `VK_GITHUB_TOKEN`
- `GITHUB_TOKEN`
- `github_token` in the active configuration file

A configured App that is not installed, rejects the requested permission, or
fails to authenticate reports the cause; `vk` does not silently fall back to a
personal token. Without an App configuration, the commands keep this existing
personal-token behaviour. The personal token needs read access for pull request
and issue data; use `public_repo` for public repositories or `repo` for private
repositories. See the [GitHub token guide](github-token.md) for token creation
and storage details and [GitHub App permissions](#github-app-permissions) for
the grants each command requests.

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

When a bare number or branch lookup uses an explicitly supplied repository
value that fails validation, `vk` rejects it as an invalid reference without
falling back to `FETCH_HEAD` or `origin`. Only an absent default repository
uses those Git sources. A full GitHub URL names its own repository and does not
read the default.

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
page GitHub returns. When no thread remains after the applicable selection —
the file filters, or the single thread picked out by a `#discussion_r<ID>`
fragment — `vk` reports the empty state and returns before reading reviews. A
pull request whose threads are all resolved therefore shows no review summary,
unless you name one of its discussions with a fragment. The summary is not the
pull request's review decision: GitHub keeps an earlier `CHANGES_REQUESTED` in
force until that author submits a later decisive review or the review is
dismissed, so the newest review can be `COMMENTED` while the decision is still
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

If the repository or issue does not exist, `vk issue` reports
`issue #N not found`, where `N` is the requested number. Issue numbers must fit
GraphQL's signed 32-bit `Int` range; an out-of-range number is rejected before
the request is sent.

## Focus on one discussion

Pass a GitHub discussion fragment to show one review thread:

```bash
vk pr 191#discussion_r123456789
```

When a `#discussion_r<ID>` fragment is present, file filters are ignored and
both resolved and unresolved threads are searched so the specific discussion
can be found.

## Resolve a review thread

Resolve a pull request review thread with:

```bash
vk resolve https://github.com/leynos/vk/pull/191#discussion_r123456789
```

The resolver first locates the thread through GitHub GraphQL. Default builds
reject `-m` and `--message` with exit code 2 before sending a request. Use
`vk reply` first and then `vk resolve`. Only builds with the optional feature
apply `--http-timeout` and `--connect-timeout` to the REST reply. Both options
parse in default builds but have no effect on GraphQL.

When `vk` is built with the `unstable-rest-resolve` feature, `-m` or
`--message` posts a reply before resolving:

```bash
vk resolve https://github.com/leynos/vk/pull/191#discussion_r123456789 \
  --message "Addressed in the latest commit."
```

Omitting `-m` or `--message` resolves the thread without posting a reply. On a
host without an App configuration, supplying a message in a build with
`unstable-rest-resolve` uses the personal token from `--github-token`,
configuration, or the environment. To post a reply under a personal token on a
host that has an App configuration, supply a message together with a non-empty
`--github-token`, in a build with `unstable-rest-resolve` enabled.

When `vk` resolves as the GitHub App, GitHub attributes the resolution to the
App installation rather than to a person. This is expected, including for
review bots that react to thread resolution. Any supplied `--message` value,
including an empty or whitespace-only one, is refused before any request under
the App identity; omit `--message` to resolve without posting a reply. The
dedicated reply posting identity in ADR 004 belongs to `vk reply`.

App reads retry transient transport failures and server errors for up to three
attempts, each admitted through the shared request ledger. Mutations are sent
once and never retried automatically. If a mutation response is lost,
ambiguous, or carries no resolved-thread payload, `vk resolve` reports that the
outcome is uncertain and instructs the operator to check the review thread
before running it again.

To find the thread, the resolver queries the pull request's `reviewThreads`
connection and scans the first 100 comments in each thread for the requested
`fullDatabaseId`. A comment beyond the first 100 comments of a thread is not
found.

`--http-timeout SECS` sets the total deadline for the REST reply request,
including connection, request, and response handling; its default is 10 seconds.
`--connect-timeout SECS` sets the connection deadline; its default is 5
seconds. A 404 response from the reply endpoint emits a warning and continues
with GraphQL resolution. Any other non-2xx response or a timeout aborts before
GraphQL resolution, retaining the reply route and status or deadline details in
the diagnostic. If the reply succeeded but resolution could not be confirmed,
check the thread and retry resolution without `--message` to avoid a duplicate.

The global `--transcript PATH` option, also configurable through
`VK_TRANSCRIPT`, records each completed GraphQL exchange made during resolution
as JSON Lines. With personal authentication, each entry contains the request
payload and up to 500 characters of the response body, with a trailing `...`
appended when truncated; a transport failure, including a response-body read
failure after headers arrive, produces no entry for that attempt.
App-authenticated entries contain only the GraphQL operation and HTTP status.
REST reply traffic is not included. The transcript file is created or truncated
before the GraphQL lookup starts. Personal transcript entries may contain
sensitive repository content; protect the file accordingly. If the transcript
cannot be opened, `vk` emits a `WARN` event and continues without recording,
matching the other GraphQL commands. The default log filter shows errors only;
set `RUST_LOG=warn` (or a more specific filter) to see the warning.

### GraphQL networking limitations

The GraphQL client sends requests directly through Hyper and rustls. It does
not honour the `HTTP_PROXY` or `HTTPS_PROXY` environment variables, and it does
not follow redirects. Use a directly reachable GraphQL endpoint; this
deliberate transport boundary is recorded in
[ADR 001](adrs/adr-0001-github-api-client-modernisation.md) and explained in the
[GraphQL transport migration guide](graphql-transport-migration-guide.md).

## Reply to a comment (experimental)

`vk reply` posts one public, notifying reply from a dedicated account and
checks the stored comment. It leaves the thread open. Support for deleted users
and mannequins still awaits live verification. An unusable author cannot be
mentioned.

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
lifecycle policy and the API origin. Only `https://api.github.com` and HTTP
loopback IP addresses for testing are supported. Accepted loopback origins are
normalized before constructing requests. Replace any other `api_origin` before
upgrading. Personal token and transcript flags are rejected.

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
interrupted. A 201 response establishes `posted` immediately, but the reply
counts as verified only when the returned comment belongs to the intended
repository and discussion and a second read finds the same comment there. Each
of these outcomes exits with code 5 and `write_state` `posted`:

- `post_response_invalid`: the answer to the write is incomplete or names
  another repository, discussion or comment. `reply_url` is given only when the
  answer ties that link to the intended discussion, and is otherwise absent.
- `read_back_failed` or `read_back_mismatch`: the second read failed, or found
  another comment, author, place or body. `reply_url` names the accepted reply.

A comment exists in all of these cases, and the command does not post again.
Without a `reply_url`, look for the reply by its tracking ID. Unless a visible
tracking line was requested, GitHub does not show the ID on the page, because
it is in a hidden marker. Search the raw comment bodies instead; for a reply in
a review thread, use `pulls` in place of `issues`:

```bash
gh api --paginate repos/OWNER/REPO/issues/NUMBER/comments \
  --jq '.[] | select(.body | contains("TRACKING-ID")) | .html_url'
```

If the comment being answered belongs to another repository, pull request or
issue than the one requested, the command stops with `target_mismatch` or
`unexpected_target_url`, exit code 4, before it posts anything.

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
key are ignored, and `--github-token` is refused. `vk pr`, `vk issue`, and
`vk resolve` also use this App when the host file below exists; an explicit
non-empty `--github-token` selects a personal token instead. The App must be
installed on the repository with the grants listed under
[GitHub App permissions](#github-app-permissions). Contents is what lets a pull
request watch see the head commit of a private repository; without it GitHub
refuses the token and the watch exits 3. Set `RUST_LOG=vk=debug` to see why a
response could not be interpreted.

Operators upgrading a host that already has `watch-host.toml` should approve
the additional `pull_requests: read`, `issues: read`, and `contents: write`
grants on the App and its installation before upgrading `vk`; the next
`vk issue` or `vk resolve` reports the withheld grant rather than falling back.
With no `VK_WATCH_HOST_CONFIG` override, hosts without the default file keep
their previous identity selection. The file name stays `watch-host.toml` for
compatibility.

Use an absolute `XDG_CONFIG_HOME` for default discovery. If it is missing,
empty or relative, VK uses an absolute `HOME` and its `.config` directory. With
neither absolute path available, set `VK_WATCH_HOST_CONFIG` explicitly. The
host file must be a regular UTF-8 TOML file of at most 64 KiB. On Unix, remove
write access for the group and other users before upgrading.

Create `~/.config/vk/watch-host.toml` (or
`$XDG_CONFIG_HOME/vk/watch-host.toml`):

```toml
app_id = 123456
```

The App's private key is read from `github-app.pem` in the same directory. The
key file must be readable by its owner only (`chmod 600`); `vk` refuses a key
that other users can read or write. A key that cannot be read, parsed, or used
to sign fails as an App authentication error naming the key; a watch exits 3
with the matching authentication code. A token GitHub refuses, or an
installation that cannot read the target, is `access_denied` for a watch.

Table: Keys of `watch-host.toml`.

| Key                 | Default                  | Meaning                                                                  |
| ------------------- | ------------------------ | ------------------------------------------------------------------------ |
| `app_id`            | required                 | The App ID or client ID.                                                 |
| `private_key_path`  | `github-app.pem`         | Key location; a relative path is resolved from the file's directory.     |
| `api_origin`        | `https://api.github.com` | Only GitHub.com, or an `http://` loopback address for tests, is allowed. |
| `poll_interval_min` | `60s`                    | Shortest pause between reads.                                            |
| `poll_interval_max` | `120s`                   | Longest pause between reads.                                             |
| `rest_reserve`      | `1500`                   | REST calls per hour that App commands leave unspent.                     |
| `graphql_reserve`   | `1000`                   | GraphQL points per hour that App commands leave unspent.                 |

These keys decide where a credential is created and sent, so they are read only
from this file. They cannot be set in `.vk.toml`, in a `[cmds.watch]` section,
or through `VK_CMDS_WATCH_*` variables, and the file may not use `extends`.
`VK_WATCH_HOST_CONFIG` names an alternative file, so whoever sets the
environment chooses the key, so set it only where they are trusted to. Without
a non-empty `--github-token` override, a path naming no file makes `vk pr`,
`vk issue`, and `vk resolve` report a GitHub App configuration error. They do
not fall back to a personal token. A non-empty CLI token selects personal
authentication before host-file loading and bypasses that error.

#### GitHub App permissions

Each command mints an installation token for one repository:

| Command                   | Requested repository permissions                                    |
| ------------------------- | ------------------------------------------------------------------- |
| `vk pr`                   | `metadata: read`, `pull_requests: read`                             |
| `vk issue`                | `metadata: read`, `issues: read`                                    |
| `vk resolve`              | `metadata: read`, `pull_requests: read`, `contents: write`          |
| `vk watch` (pull request) | `metadata`, `contents`, `pull_requests`, `checks`, `statuses`: read |
| `vk watch --required`     | the pull-request grants plus `administration: read`                 |
| `vk watch` (workflow run) | `metadata`, `actions`: read                                         |

The `vk pr` grant also covers finding the pull request for the current branch
when no reference is given. Watch grants remain read-only. Approving
`contents: write` means a holder of the App private key can mint a token that
can change repository contents. Keep the key readable by its owner only. In a
private repository, GitHub refused `resolveReviewThread` with `metadata: read`
and `pull_requests: write`. It succeeded on a fresh thread with
`metadata: read`, `pull_requests: read`, and `contents: write`. These checks
establish a working combination without establishing a minimum grant.

### Shared request allowance

Every App-authenticated command on a host spends the same GitHub App allowance,
including `vk pr`, `vk issue`, `vk resolve`, and `vk watch`. They keep a small
ledger in `$XDG_STATE_HOME/vk/watch-ledger.json` (by default
`~/.local/state/vk/`). It holds counts and times only, never a credential or a
repository name. Through it, concurrent invocations together leave the
configured reserve unspent, send at most four requests at once, and all honour
a pause that GitHub asked any one of them for.

App diagnostics report the failure class and requested permissions without
quoting GitHub response bodies. A rate-limited HTTP 403 response is reported as
rate limiting rather than as a missing permission. With `--transcript`,
App-authenticated requests record only the GraphQL operation name and HTTP
status, never request variables or response content.

A request the ledger does not admit is not sent. The watch waits and asks
again, and if the deadline arrives first it exits with code 8 and one of these
`last_observation.blocking` values: `quota_reserve` (reads resume when GitHub's
window resets), `rate_limit_cooldown`, `quota_busy`, or
`quota_ledger_unavailable`. A ledger that cannot be locked or parsed stops all
requests instead of allowing unmetered polling. To start again from GitHub's
next reply, stop every App-authenticated command on the host, since the file
holds their requests in flight, and then delete it.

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
