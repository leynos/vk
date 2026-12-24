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

When `watch-host.toml` configures a GitHub App, `vk pr`, `vk issue`, and
`vk resolve` use the App unless a non-empty `--github-token` is passed. Hosts
without that file keep using this personal token.

Once set, `vk` can run normally:

```bash
vk <pull-request-url-or-number>
```

## Dedicated reply credential

For the experimental
[reply command](users-guide.md#reply-to-a-comment-experimental), provision a
separate account with permission to comment. The design assumes a classic
personal access token with `public_repo` for public repositories or `repo` for
private ones. Store a single token in a private regular file. Set
`[reply].github_token_file` to its absolute path or a path beginning with `~/`.
Set both the file and the default configuration to mode 0600 on Unix. Do not
pass this token as a global option, place it in the environment or share it
with other commands.
