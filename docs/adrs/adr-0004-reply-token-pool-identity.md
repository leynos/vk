# Architectural decision record (ADR) 004: `vk reply` posts through the comment-token pool

## Status

Proposed.

## Date

2026-12-14.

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
lifecycle account, and never tries a second token. `vk reply` departs from that
single-file layout, as the decision outcome records.

The question is which identity `vk reply` posts as, how it obtains the
credential, and how it knows that the credential is not the lifecycle
account's. ADR 003 answers the corresponding question for `vk watch` with a
GitHub App; this record is numbered 004 so that the two do not collide.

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
| D. Read the pool in-process (recommended) | A pool account         | Yes                            | A `[reply]` table           |

_Table 1: Posting identities compared._

Option B keeps the reply outside `vk`'s tests and adds Bash, `awk`, GNU `shuf`,
GNU `date`, `jq`, and `gh` as runtime dependencies. Option C would make every
reply come from one bot account, so all conversations would share one allowance
again, and whether CodeRabbit converses with another bot at all is not
established.

For option D, the lifecycle login has to come from somewhere. Parsing `gh`'s
private `hosts.yml`, and asking GitHub who the personal token belongs to, are
rejected. The design document's §7 compares the four sources. `gh api user`,
run with the token variables removed, is the default, and a `lifecycle_login`
key in the configuration overrides it.

## Decision outcome / proposed direction

Adopt option D.

- The pool is the list of token files named by `github_token_files` in the
  `[reply]` table of `$XDG_CONFIG_HOME/vk/config.toml`, else
  `$HOME/.config/vk/config.toml`. An entry is an absolute path or starts with
  `~/`. Each file is read through a directory capability, must hold exactly one
  token, must be at most 64 KiB, and on Unix must grant no access to group or
  others. The configuration file is subject to the same mode rule.
- A token file's content, after surrounding whitespace is removed, is one
  record: non-empty, ASCII, free of whitespace and control characters, and at
  most 255 bytes. Every listed file is validated before the draw. A malformed
  or unreadable file, or an empty list, is an error.
- One entry is drawn uniformly at random per invocation, before any network
  request. No second entry is ever drawn.
- The lifecycle login is the `lifecycle_login` key of `[reply]` when that key is
  set. Otherwise it is the output of `gh api user --jq .login` for the
  `github.com` host, run with `GH_TOKEN`, `GITHUB_TOKEN`, `GH_HOST`,
  `GH_ENTERPRISE_TOKEN`, `GH_CONFIG_DIR`, and `XDG_CONFIG_HOME` removed from
  its environment, with `HOME` set to the home directory of the account that
  runs `vk` as read from the password database, and with
  `--hostname github.com` given explicitly. Removing the first four means that
  neither a token nor an inherited host setting can supply a login for a
  different account. Overriding rather than merely removing the directory
  selectors is what fixes the configuration directory: with only
  `XDG_CONFIG_HOME` removed, `gh` would still fall back to `$HOME/.config/gh`,
  so an inherited `HOME` would choose the account. The proxy and trust-root
  variables (`HTTPS_PROXY`/`https_proxy`, `HTTP_PROXY`/`http_proxy`,
  `ALL_PROXY`/`all_proxy`, `NO_PROXY`/`no_proxy`, `SSL_CERT_FILE`, and
  `SSL_CERT_DIR`) are removed as well, so an inherited proxy paired with an
  inherited certificate root cannot read the credential and answer with a login
  of its choosing. Both spellings are listed because Go honours either. Proxy
  support for the lookup is deliberately not offered; a host without direct
  egress must use `lifecycle_login`. A failure of that lookup, or a login that
  does not match the pattern, stops the command. The login is not read from the
  environment or the command line.
- The `gh` lookup is trusted only when the active `gh` account on `github.com`
  is the lifecycle account the operator intends. `gh auth switch` can change
  that account at any time, so a `gh` that is active as a pool account would
  report the pool account's login while the real lifecycle account goes
  uncompared, and a drawn lifecycle token would then pass the preflight. The
  command therefore requires the trusted `lifecycle_login` key, or the trusted
  `trust_gh_lifecycle_account` assertion in the same `[reply]` table; when
  neither is present it stops rather than comparing two logins it cannot
  attribute.
- Before the target is read, `GET /user` with the drawn token must succeed and
  return a login that differs, without regard to case, from the lifecycle
  login. Otherwise nothing is posted.
- The same token performs the target read, the single write, and the
  read-back. No personal token is read; `--github-token` with `reply` is a
  usage error.
- An authentication, permission, or rate-limit failure ends the invocation.
  It is reported, not retried, and never answered with another token.
- The token is held in a type whose `Debug` output is redacted, and appears
  in no diagnostic, log event, metric label, snapshot, or transcript.
  Diagnostics also omit the pool's and the lifecycle account's logins.
- The API origin comes from the `[reply]` table alone, so that no environment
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

- The check is a deny-list of one login. A stale `lifecycle_login` override
  weakens the check to "not the old account". An allow-list of pool logins
  would be stronger but would put account names in configuration and diverge
  from the shell helper.
- The `gh` default follows whichever account `gh` is logged in as, and
  `gh auth switch` can change it at any time, so it is accepted only together
  with the trusted `trust_gh_lifecycle_account` assertion. A host that relies
  on it keeps a standing claim that a later switch can falsify; setting
  `lifecycle_login` removes the claim and the ambiguity together.
- The `gh` default depends on `gh` being present, logged in, and not shadowed on
  `PATH`. On a host where it is not, `vk reply` refuses to post until
  `lifecycle_login` is set.
- The shell helper makes no permission check on the pool file, so a pool that
  works there may be refused here until its mode is narrowed.
- An invocation that fails for a rate limit can be rerun by its caller, and a
  rerun draws again. Within one process the no-rotation rule is enforced;
  across processes it is the caller's obligation, and no host-wide cooldown is
  provided (design §17).
- A same-user process can read the pool directly. This decision governs what
  `vk reply` does, not what such a process can do.
- The behaviour against GitHub will be established by tests against a local
  stand-in for its API and one operator-run probe.

## Resolved decisions

The repository owner resolved the four questions that this record previously
listed as outstanding, on 14 December 2026.

- `gh api user` is the default source for the lifecycle login, and a
  `lifecycle_login` key in `[reply]` overrides it. Because the active `gh`
  account can be switched, the `gh` answer is used only when the same table sets
  `trust_gh_lifecycle_account = true`.
- An over-permissive token file, or `config.toml`, is refused, not warned about.
- A host-wide cooldown after a rate-limit response is not needed, and is not
  part of this decision.
- This record keeps the number 004.
