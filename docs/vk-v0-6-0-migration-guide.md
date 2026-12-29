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

## New commands leave existing configuration alone

`vk watch` waits for a pull request's or workflow run's checks as a GitHub App
installation, and never reads the personal token; see
[Watch CI for a pull request](users-guide.md#watch-ci-for-a-pull-request).
`vk context --json` describes the commands to an agent; see
[Describe the commands to an agent](users-guide.md#describe-the-commands-to-an-agent).
Existing configuration needs no change beyond those described above, but
`vk watch` needs new setup: a GitHub App, its host configuration, and the App's
private key; see [Set up the GitHub App](users-guide.md#set-up-the-github-app).

### New experimental reply command

The new, opt-in `vk reply` posts one public reply using a dedicated credential.
Existing commands keep their behaviour and need no configuration change. Only
callers using this experimental command need `[reply].github_token_file` in the
default host configuration. Project preferences under `[cmds.reply]` are
optional. See
[Reply to a comment](users-guide.md#reply-to-a-comment-experimental).

## `vk resolve` honours transcript options

`vk resolve` now records each completed GraphQL exchange when the global
`--transcript PATH` option or `VK_TRANSCRIPT` is set. Previously the option and
environment variable had no effect on `vk resolve`. Each entry contains the
request payload and up to 500 characters of the response body, with a trailing
`...` appended when truncated; see
[Resolve a review thread](users-guide.md#resolve-a-review-thread).

If the transcript cannot be opened, `vk` emits a `WARN` event and continues
without recording. The default log filter shows errors only; set
`RUST_LOG=warn` to see the warning.

## Check redirected output

Scripts that redirect `vk pr` or `vk issue` should check the exit status before
using the output. A failed write or flush to standard output now exits with
status 1 instead of 0. Standard error shows `Error: io error: <detail>`, where
the operating system supplies the detail. Discard partial output, check the
destination permissions and available space, then retry. A closed pipe still
ends quietly with status 0.

For example, `vk pr not-a-ref` now leaves standard output empty and reports
`Error: invalid reference` on standard error. Scripts that expect an opening
banner should handle reference errors before parsing the output.

## Verification

Run the repository gates after upgrading:

```sh
make check-fmt
make lint
make test
```

## Missing discussion targets return status 3

A missing `#discussion_r<ID>` target now returns exit status 3, including a
`pr` request with no threads. Previously this could return status 0. Update
scripts that treated empty output as a successful discussion lookup. See
[focus on one discussion](users-guide.md#focus-on-one-discussion).

## Timeout settings apply to REST writes

`--http-timeout`, `--connect-timeout`, `VK_HTTP_TIMEOUT` and
`VK_CONNECT_TIMEOUT` are rejected for `pr` and `issue`. `watch` and `context`
reject the CLI timeout flags before loading global settings; they do not load
the timeout environment variables. They are also rejected for `resolve` without
a non-blank reply message when REST resolution is enabled. Without that
feature, any supplied message returns the unavailable-reply error first,
including a blank message. A resolve request without a message rejects timeout
settings in either build. Remove these flags and configuration keys and unset
the environment variables for commands without REST writes. See the
[REST reply timeout guidance](users-guide.md#resolve-a-review-thread).

## API destination overrides require trusted URLs

`GITHUB_GRAPHQL_URL` and `GITHUB_API_URL` accept HTTPS or HTTP to a numeric
loopback address. Remote HTTP, embedded credentials, queries and fragments are
refused with an invalid API endpoint error before the transcript is created.
Replace remote HTTP overrides with HTTPS and remove embedded credentials,
queries and fragments. `GITHUB_API_URL` is read only for a non-blank
`resolve --message` reply. See
[trusted API destinations](users-guide.md#choose-a-trusted-api-destination).
