# Architectural decision record (ADR) 004: `vk reply` posts through the comment-token pool

## Status

Proposed.

## Date

2026-12-12.

## Context and problem statement

`vk pr`, `vk issue`, and `vk resolve` authenticate with one personal token,
taken from `--github-token`, `VK_GITHUB_TOKEN`, `GITHUB_TOKEN`, or
`github_token` in the configuration file. A proposed `vk reply` command posts
comments on pull requests, many of them addressed to review bots.
[VK reply design](../vk-reply-design.md) describes the command.

CodeRabbit limits conversations per commenting account. Replies posted from the
account that owns the pull request, called the lifecycle account here, spend
the allowance that account's reviews need. The operator's agent skills already
route manual comments through a pool of other accounts: the file
`~/.local/share/github-tokens` holds one token per line, a shell helper draws
one at random for each comment, refuses a token that authenticates as the
lifecycle account, and never tries a second token.

The question is which identity `vk reply` posts as, how it obtains the
credential, and how it knows that the credential is not the lifecycle
account's. ADR 003, on the unmerged `watch-subcommand` branch, answers the
corresponding question for `vk watch` with a GitHub App; this record is
numbered 004 so that the two do not collide.

## Decision drivers

- The reply must not be attributed to the lifecycle account.
- The rules must be the pool's existing rules, so that the shell helper and
  `vk reply` are interchangeable and neither weakens the other.
- A failure must never be answered by trying another identity.
- A token must not reach an argument vector, an environment variable, a log,
  or a diagnostic.
- Tests must be able to supply a pool, an identity, and an API origin without
  changing the process environment.

## Options considered

| Option                                    | Author of the reply    | Spares the lifecycle allowance | New host set-up             |
| ----------------------------------------- | ---------------------- | ------------------------------ | --------------------------- |
| A. The personal token                     | The lifecycle account  | No                             | None                        |
| B. Run the existing shell helper          | A pool account         | Yes                            | None                        |
| C. A GitHub App installation, as `watch`  | The App's bot identity | Unknown                        | Register and install an App |
| D. Read the pool in-process (recommended) | A pool account         | Yes                            | One host-file key           |

_Table 1: Posting identities compared._

Option B keeps the reply outside `vk`'s tests and adds Bash, `awk`, GNU `shuf`,
GNU `date`, `jq`, and `gh` as runtime dependencies. Option C would make every
reply come from one bot account, so all conversations would share one allowance
again, and whether CodeRabbit converses with another bot at all is not
established.

For option D, the lifecycle login has to come from somewhere. Running
`gh api user`, parsing `gh`'s private `hosts.yml`, and asking GitHub who the
personal token belongs to were each considered; the design document's §7
compares them.

## Decision outcome / proposed direction

Adopt option D.

- The pool is the regular file `$HOME/.local/share/github-tokens` unless
  trusted host configuration names another path. It is read through a directory
  capability, must be at most 64 KiB, and on Unix must grant no access to group
  or others.
- A record is a non-blank line that does not begin with `#`. A malformed
  record invalidates the pool; an empty pool is an error.
- One record is drawn uniformly at random per invocation, before any network
  request. No second record is ever drawn.
- The lifecycle login is the `lifecycle_login` key of
  `~/.config/vk/reply-host.toml`. It is not read from the environment, the
  command line, or `[cmds.reply]`, and there is no fallback when it is absent.
- Before anything else is sent, `GET /user` with the drawn token must succeed
  and return a login that differs, without regard to case, from the lifecycle
  login. Otherwise nothing is posted.
- The same token performs the target read, the single write, and the
  read-back. No personal token is read; `--github-token` with `reply` is a
  usage error.
- An authentication, permission, or rate-limit failure ends the invocation.
  It is reported, not retried, and never answered with another token.
- The token is held in a type whose `Debug` output is redacted, and appears
  in no diagnostic, log event, metric label, snapshot, or transcript.
  Diagnostics also omit the pool's and the lifecycle account's logins.
- The API origin comes from host configuration alone, so that no environment
  variable can direct a pool token elsewhere.

## Goals and non-goals

- Goals:
  - Keep manual replies off the lifecycle account's conversation allowance.
  - Match the pool contract the skills already follow.
  - Fail closed whenever the pool or an identity cannot be established.
- Non-goals:
  - Managing, validating in bulk, or balancing the pool.
  - Isolating the pool from other processes of the same user.
  - Changing how `pr`, `issue`, `resolve`, or `watch` authenticate.

## Known risks and limitations

- The check is a deny-list of one login. A stale `lifecycle_login` weakens it
  to "not the old account". An allow-list of pool logins would be stronger but
  would put account names in configuration and diverge from the shell helper.
- The shell helper makes no permission check on the pool file, so a pool that
  works there may be refused here until its mode is narrowed.
- An invocation that fails for a rate limit can be rerun by its caller, and a
  rerun draws again. Within one process the no-rotation rule is enforced;
  across processes it is the caller's obligation unless a host-wide cooldown is
  added later.
- A same-user process can read the pool directly. This decision governs what
  `vk reply` does, not what such a process can do.
- The behaviour against GitHub will be established by tests against a local
  stand-in for its API and one operator-run probe.

## Outstanding decisions

- Whether `gh api user` should be a fallback source for the lifecycle login
  when the host file does not supply it.
- Whether an over-permissive pool file is refused or only warned about.
- Whether a host-wide cooldown after a rate-limit response belongs in the
  first release.
- Whether this record keeps the number 004 if it merges before ADR 003.
