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
non-empty path. See the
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

The resolver uses GitHub GraphQL. When `vk` is built with the
`unstable-rest-resolve` feature, `-m` or `--message` posts a reply before
resolving:

```bash
vk resolve https://github.com/leynos/vk/pull/191#discussion_r123456789 \
  --message "Addressed in the latest commit."
```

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
the diagnostic.

### GraphQL networking limitations

The GraphQL client sends requests directly through Hyper and rustls. It does
not honour the `HTTP_PROXY` or `HTTPS_PROXY` environment variables, and it does
not follow redirects. Use a directly reachable GraphQL endpoint; this
deliberate transport boundary is recorded in
[ADR 001](adrs/adr-0001-github-api-client-modernisation.md) and explained in the
[GraphQL transport migration guide](graphql-transport-migration-guide.md).

## Troubleshoot terminal output

`vk` renders comments with terminal Markdown and uses emoji to make output
easier to scan. If these render as unexpected characters, use a UTF-8 locale:

```bash
export LANG=C.UTF-8
```

`vk` prints a warning when it detects a non-UTF-8 locale.

## Related reference

- [README](../README.md): concise overview and quick examples.
- [GitHub token guide](github-token.md): token creation and storage.
- [Ortho Config users' guide](https://github.com/leynos/ortho-config/blob/00d273c3bf3fa0b8009195c67be354df907c4a41/docs/users-guide.md):
  configuration discovery, merge precedence, and file formats.
- [VK design](vk-design.md): behaviour rationale and architecture.
