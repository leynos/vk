# vk v0.6.0 migration guide

`vk` v0.6.0 upgrades the embedded `ortho_config` library from v0.11.0 to
v0.12.0. The command-line grammar is unchanged, but configuration-file
selection, subcommand loading, and collection precedence now follow the
release's fail-closed rules. Review this guide before upgrading an existing
installation.

## Explicit configuration files now fail closed

A non-empty `--config-path` or `VK_CONFIG_PATH` value must name a readable file
in an enabled format. A missing, unreadable, malformed, or disabled-format file
now fails the run with a `configuration error`, even when automatic discovery
would have found another file. Previously an unreadable selected file could be
suppressed by a successful automatic candidate.

Leave `VK_CONFIG_PATH` unset or empty to keep automatic discovery. An empty
`--config-path=` is rejected because the option requires a non-empty path; it
does not fall back to automatic discovery.

## A selected file covers subcommands too

A selected file supplies global settings and each subcommand's `[cmds.<name>]`
section. The selected file replaces automatic file discovery, so a conflicting
automatic `[cmds.<name>]` value no longer takes part. Environment values
(`VK_CMDS_<NAME>_*`) and command-line flags still take precedence over the
selected file.

Without a selector, subcommand loading still uses automatic discovery and its
existing precedence.

## Arguments after `--` are literals

Everything after `--` is a positional argument. A file filter such as
`vk pr 1 -- --config-path=missing.toml` is treated as a literal file name and
never as a configuration selector.

## Collection values follow the selected source

For a selected file that uses `extends`, a `[cmds.<name>]` list in a parent and
a later list of the same key in the child are concatenated, parent first.
Automatic discovery keeps the upstream overlay behaviour, where the child
replaces the parent list. Environment and command-line lists replace either
form.

## Windows path handling

Relative selectors are anchored to the injected or process working directory. A
Windows drive-relative selector such as `C:selected.toml`, or a selector that
still has no absolute drive after anchoring, is rejected instead of resolving
against process state.

## GitHub App identity for existing commands

`vk watch` waits for a pull request's or workflow run's checks as a GitHub App
installation, and never reads the personal token; see
[Watch CI for a pull request](users-guide.md#watch-ci-for-a-pull-request).
`vk context --json` describes the commands to an agent; see
[Describe the commands to an agent](users-guide.md#describe-the-commands-to-an-agent).
On a host with `watch-host.toml`, `vk pr`, `vk issue`, and `vk resolve` now
use the same GitHub App identity instead of a configured personal token. An
explicit non-empty `--github-token` selects the personal token for one
invocation and bypasses host-file loading. With no `VK_WATCH_HOST_CONFIG`
override, hosts without the default file keep their previous identity
selection. See
[Authenticate with GitHub](users-guide.md#authenticate-with-github).

### Upgrade an existing GitHub App host

Before upgrading a host with `watch-host.toml`, approve the App's additional
`pull_requests: read`, `issues: read`, and `contents: write` grants and approve
them for its repository installation. `vk issue` and `vk resolve` report a
withheld grant instead of falling back to a personal token. A holder of the App
private key can mint a token with the contents write grant, so retain the host
file and key permissions described under
[Set up the GitHub App](users-guide.md#set-up-the-github-app) and review the
[per-command grants](users-guide.md#github-app-permissions).

On that host, `vk resolve --message` is refused under the App even when its
value is empty or whitespace-only. Omit `--message` to resolve without posting
a reply. To post a reply with a personal token on that host, build with
`unstable-rest-resolve` enabled and supply a message together with a non-empty
`--github-token`. A host without an App configuration keeps the previous
personal-token behaviour with its configured or environment token. See
[Resolve a review thread](users-guide.md#resolve-a-review-thread).

Without a non-empty `--github-token` override, a missing file selected by
`VK_WATCH_HOST_CONFIG` makes `vk pr`, `vk issue`, and `vk resolve` report a
GitHub App configuration error. They do not fall back to a personal token. An
explicit non-empty CLI token selects personal authentication before host-file
loading. Unset the variable to use normal host-file discovery, or point it at
an existing trusted file. See
[Set up the GitHub App](users-guide.md#set-up-the-github-app).

### New experimental reply command

The new, opt-in `vk reply` posts one public reply using a dedicated credential.
Only callers using this experimental command need `[reply].github_token_file`
in the default host configuration. Project preferences under `[cmds.reply]` are
optional. See
[Reply to a comment](users-guide.md#reply-to-a-comment-experimental).

## `vk resolve` honours transcript options

`vk resolve` now records each completed GraphQL exchange when the global
`--transcript PATH` option or `VK_TRANSCRIPT` is set. Previously the option and
environment variable had no effect on `vk resolve`. With personal
authentication, each entry contains the request payload and up to 500
characters of the response body, with a trailing `...` appended when truncated.
App-authenticated entries contain only the GraphQL operation and HTTP status.
See [Resolve a review thread](users-guide.md#resolve-a-review-thread).

If the transcript cannot be opened, `vk` emits a `WARN` event and continues
without recording. The default log filter shows errors only; set
`RUST_LOG=warn` to see the warning.

## `api_origin` accepts only GitHub.com or a loopback address

`vk reply` and `vk watch` send credentials only to `https://api.github.com`, or
over plain HTTP to an IPv4 or IPv6 loopback address for tests. Every other
origin is refused, including other `https://` hosts and `localhost` spelt as a
name.

Both commands are new in v0.6.0, so an upgrade from v0.5.0 has nothing to
change. Installations that built either command from an earlier development
revision should check two files before upgrading:

- In the `[reply]` table of the default host configuration, remove
  `api_origin` or set it to `https://api.github.com`. Earlier revisions of
  `vk reply` accepted any `https://` origin, which is now refused. See
  [Reply to a comment](users-guide.md#reply-to-a-comment-experimental).
- In `watch-host.toml`, remove `api_origin` or set it to
  `https://api.github.com` if it names anything else. `vk watch` refused other
  origins before, and still does. See
  [Set up the GitHub App](users-guide.md#set-up-the-github-app).

## `vk resolve` rejects `--message` in default builds

Default builds reject `vk resolve -m` and `--message` with exit code 2 before
making any request, and direct users to `vk reply`. Scripts that relied on a
successful `vk resolve --message` while the message was discarded must use
`vk reply` followed by `vk resolve` instead. See
[Resolve a review thread](users-guide.md#resolve-a-review-thread) for the
default and feature-enabled behaviour.

Builds with `unstable-rest-resolve` look up the thread before posting an
optional REST reply. With `--transcript`, the file is created before the
lookup; if it cannot be opened, resolution continues without recording. If the
reply is posted but resolution cannot be confirmed, the error reports the
posted reply and advises checking the thread before retrying without
`--message`, avoiding a duplicate reply. See
[Resolve a review thread](users-guide.md#resolve-a-review-thread) for the full
recovery guidance.

## Verification

Run the repository gates after upgrading:

```sh
make check-fmt
make lint
make test
```
