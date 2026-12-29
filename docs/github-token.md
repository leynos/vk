# Creating a GitHub Token for vk

Without a GitHub App host configuration, `vk` authenticates to the GitHub
GraphQL API using a personal access token (PAT); see the
[users' guide](users-guide.md#authenticate-with-github) for when the App is
selected instead. Follow these steps to create a personal token:

<!-- mdformat off -->

1. Visit <https://github.com/settings/tokens> and choose **Generate new token**.
   GitHub may prompt for a classic or fine‑grained token – either works.
2. Give the token a note and set an expiration.
3. Under **Select scopes**, enable `public_repo`. If private repositories are
   required, select the broader `repo` scope instead.
4. Click **Generate token** and copy the value.
5. Export the token as `VK_GITHUB_TOKEN` (or `GITHUB_TOKEN`):

<!-- mdformat on -->

```bash
export VK_GITHUB_TOKEN=YOUR_TOKEN
```

Alternatively, store it in `~/.config/vk/config.toml` (or a file referenced by
`VK_CONFIG_PATH`):

```toml
github_token = "YOUR_TOKEN"
```

The token can also be passed directly with `--github-token` when running `vk`.

Token precedence (highest to lowest):

- `--github-token`
- `VK_GITHUB_TOKEN`
- `GITHUB_TOKEN`
- `~/.config/vk/config.toml` (or the file referenced by
  `VK_CONFIG_PATH`)

A non-empty `--github-token` selects personal authentication for `vk pr`,
`vk issue`, and `vk resolve` and bypasses host-file loading. Otherwise, a
GitHub App host configuration selects App authentication.

`VK_WATCH_HOST_CONFIG` can select an App configuration even when the default
host file is absent. Without the CLI token override, a missing explicitly
selected file produces a configuration error. When no host-file override is set
and the default file is absent, the existing personal-token rules apply.

Once set, `vk` can run normally:

```bash
vk <pull-request-url-or-number>
```

## Dedicated reply credential

For the experimental
[reply command](users-guide.md#reply-to-a-comment-experimental), provision a
separate account with permission to comment. The design assumes a classic
personal access token with `public_repo` for public repositories or `repo` for
private ones. Store each token in a private regular file. Set
`[reply].github_token_file` to its absolute path or a path beginning with `~/`,
or name a pool of files in `[reply].github_token_files`. On Unix, every token
file and the default configuration must have no group or other permission bits;
newly created files can use mode `0600`. A read-only systemd `LoadCredential`
copy can inherit an access-control list whose mask appears in the group mode
bits, which `vk` rejects as over-permissive; copy it to an operator-owned
`0600` file and reference that copy instead. Refresh that copy whenever the
service rotates or reloads its credential, before the next invocation, so `vk`
does not keep using an old token. Do not pass these tokens as global options,
place them in the environment or share them with other commands.

A pool accepts one to 64 paths. Each path may be absolute, begin with `~/`, or
begin with `${CREDENTIALS_DIRECTORY}/` for systemd `LoadCredential`
directories; the directory value must be absolute. Do not set both
`github_token_file` and `github_token_files`, and do not supply an empty list.
Each file must contain one distinct trimmed token, and every file is checked
even when another entry is selected. Name collisions and duplicate token values
stop the command before any HTTP request.

With one entry the sole file is selected automatically. With multiple entries,
select one by its final filename using `--posting-credential NAME`, for example
`--posting-credential reply-reviewer-a`. The selector is a command-line option
only; project configuration and `VK_CMDS_REPLY_*` preferences cannot choose an
account. The command authenticates that file once and uses the same account for
preview, posting, read-back and reconciliation. It never tries another pool
entry after a refusal, rate limit or uncertain write.
