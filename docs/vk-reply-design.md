# VK reply: pool-routed replies to pull request comments

**Status:** proposed; nothing in this document is implemented  
**Date:** 14 December 2026  
**Audience:** VK implementors, reviewers, and host operators  
**Inspected VK revision:** `101744e6d1146933c913cac2c4f8311f814cc4ac`  
**Takes precedence:** [ADR 004](adrs/adr-0004-reply-token-pool-identity.md) for
the posting identity, and
[ADR 001](adrs/adr-0001-github-api-client-modernisation.md) for the choice of
GitHub client

## 1. Decision

Add `vk reply <COMMENT-REFERENCE>` as one foreground, non-interactive process
per reply. Each invocation names exactly one existing comment, composes one
message from the caller's body and a small set of generated parts, posts it
once through one credential drawn at random from the host's comment-token pool,
reads the posted comment back, and exits with a documented outcome.

The command accepts two kinds of target. An inline review comment
(`#discussion_r<ID>`) is answered inside its review thread. A top-level
conversation comment (`#issuecomment-<ID>`) cannot be threaded on GitHub, so
the reply is a new conversation comment that begins with an @-mention of the
target's author and the target's URL. When that author is a bot, the reply ends
with a request to quote a tracking identifier that `vk reply` generates and
reports to its caller.

The posting identity is never the caller's own account. CodeRabbit limits
conversations per commenting account, so questions, dispositions, and replies
posted from the account that owns the pull request spend the allowance its
reviews need. The token pool exists to keep those conversations on other
accounts, and `vk reply` adopts the pool's existing contract rather than
inventing a second one.[^1]

### Design invariants

- One invocation performs at most one `POST`. Nothing beneath the command
  retries a write.
- One token is drawn per invocation, before any network request. No second
  token is ever drawn, whatever the first one's fate.
- A token that authenticates as the lifecycle account, or whose identity
  cannot be established, posts nothing.
- Every generated part of the message comes from validated API fields; the
  caller's body is carried verbatim and never interpreted.
- An ambiguous write is reported as ambiguous. It is neither success nor a
  licence to post again.
- No token, account name of the pool or lifecycle identity, or comment body
  reaches a log event, a diagnostic, a metric label, or a snapshot.
- Machine framing does not depend on a terminal, a locale, or agent
  detection, and standard input is read only when it is named as the body
  source.

## 2. Purpose and non-goals

Agents that shepherd pull requests currently post manual comments with a shell
helper that needs Bash, `awk`, GNU `shuf`, GNU `date`, `jq`, and `gh`, and they
compose the mention, the back-link, and any correlation marker by hand from
prose templates.[^1] The purpose of `vk reply` is to make that one operation a
typed, tested command: the reference is parsed rather than assembled, the
message shape is fixed rather than remembered, the identity rules are enforced
rather than described, and the result is a document a caller can act on.

The command does not:

- request, repeat, or resume a formal review. Those remain with the managed
  review queue, and `vk reply` adds no review keyword to any message;
- wait for, fetch, or classify the response. It emits what a reader needs to
  find one, and no follow-up command that does so is planned (§6);
- resolve a review thread. Resolution stays with `vk resolve` and the
  caller's own token (§13);
- create a comment that answers nothing, edit or delete a comment, or submit
  a review;
- decide whether a reply is warranted, truthful, or authorized. The caller
  establishes that before invoking the command;
- enforce a host-wide cooldown across invocations (§17);
- manage the pool. It never adds or removes a token file, and it never probes a
  pool account over the network. The listed files are read and validated
  locally before the draw (§7);
- defend against a hostile process running as the same operating-system user.
  The token files and `config.toml` are readable and writable by such a process
  whatever this command does.

## 3. Verified starting point

The statements in this section were checked against the inspected revision or
the named installed files. Statements about GitHub that were not exercised are
marked "to be confirmed".

### Existing commands

The public command enumeration contains `pr`, `issue`, `resolve`, `watch`, and
`context`. A failed command prints `Error: <message>` to standard error and
exits with 2 for a missing token, 3 for a review comment that cannot be found,
and 1 otherwise; `watch` uses its own classes, listed under §4. `watch` and
`context` emit machine-readable output, and `context` describes the whole
command tree as JSON. There is no `reply` command.[^2]

References are parsed in `src/ref_parser/`. A URL must have the host
`github.com` and a path of `owner/repo/<segment>/<number>`, with `pull` or
`pulls` accepted for pull requests and `issues` or `issue` for issues; further
path segments are ignored. A bare number takes its repository from `--repo`,
then `FETCH_HEAD`, then the `origin` remote. The only fragment recognized is
`#discussion_r<ID>`; `vk pr` also accepts that fragment alone and finds the
pull request from the current branch. No code recognizes `#issuecomment-<ID>`.

Personal tokens come from `--github-token`, `VK_GITHUB_TOKEN`, `GITHUB_TOKEN`,
or `github_token` in the configuration file, in that order. Subcommand
preferences load from `[cmds.<name>]` and `VK_CMDS_<NAME>_*` through
`ortho_config` 0.12.0, and environment reads that tests exercise take an
injected `ortho_config::EnvSource`.

### What `vk resolve` does today

`vk resolve <REF> --message <TEXT>` posts a reply only when the binary is built
with the `unstable-rest-resolve` feature, which is not a default feature.
Without it the message is accepted and discarded. With it, the command:

- trims the message and skips the request when nothing remains;
- sends `POST /repos/{owner}/{repo}/pulls/{number}/comments/{id}/replies`
  through octocrab's raw route, using the identifier from the fragment as given
  and the caller's personal token;
- treats a 404 as a warning and continues to resolve the thread, and treats
  any other non-success status or a timeout as fatal;
- neither retries nor reads the reply back, and reports no URL;
- then resolves the thread through GraphQL.

Two consequences matter here. The reply is authored by the caller's own
account, which is the account the pool exists to spare. And the route is
documented to require the identifier of a thread's first comment,[^3] while
`resolve` passes whichever comment the fragment names; what GitHub answers for
a reply's identifier is to be confirmed, but if it is a 404 the message is
dropped and the thread is resolved regardless.

### The token pool as the skills define it

The skills define the pool as the regular file `~/.local/share/github-tokens`:
one raw token per non-blank line, with full-line `#` comments ignored. The
reference helper draws one record with `shuf`, reads the lifecycle account from
the stored `gh` login with `GH_TOKEN` and `GITHUB_TOKEN` removed, verifies the
drawn token's login, refuses a token that authenticates as the lifecycle
account, posts once, and prints the comment URL. It fails closed when the pool,
the lifecycle account, or the token's identity cannot be established, never
tries another token, never prints or logs a token, and writes bounded
diagnostics that omit credentials, bodies, account names, and raw GitHub error
text. The contract also requires the caller to read back the posted comment and
its author, which the helper leaves to its caller.[^1]

`vk reply` does not use that single-file layout. It follows comenq's
list-of-files shape instead: the `[reply]` table of `config.toml` names one
token file per pool entry, and each file holds exactly one token (§10). The
draw, the lifecycle refusal, and the fail-closed rules carry over; the layout
does not.

The skills' pool file and everything under `~/.config/vk/` were deliberately
not opened while preparing this design. The present mode, size, and number of
records of any real token file are therefore unknown. §7 refuses a token file
that group or others can read, so an operator may need to narrow a file's mode
before `vk reply` uses it.

### Already on `main`

The `watch` and `context` commands are on `main`, with a design, an ADR
numbered 003, a redacting credential type, a private-file reader that refuses
group or other access, a trusted host-configuration file, and a diagnostic type
with named exit classes.[^4] This design says where `reply` reuses those pieces
rather than reimplementing them.

## 4. Public command contract

```text
vk reply <COMMENT-REFERENCE>
    (--message <TEXT> | --body-file <PATH> | --body-file -)
    [--mention]
    [--track]
    [--tracking-id <UUID>]
    [--dry-run]
    [--timeout <DURATION>]
    [--json]
    [--no-input]
```

```bash
# Answer a bot's top-level comment; the body comes from a prepared file.
vk reply "https://github.com/OWNER/REPO/pull/123#issuecomment-4567890123" \
  --body-file /tmp/pr-123-response.md --json

# Reply inside an inline review thread, body on standard input.
vk reply "https://github.com/OWNER/REPO/pull/123#discussion_r2345678901" \
  --body-file - --json <<'EOF'
Fixed in `a1b2c3d`: the bound is now checked before the read.
EOF

# Show the exact message without posting. This still draws a pool token and
# performs the identity checks and the target read, so it spends that
# account's rate limit; only the POST is skipped.
vk reply "123#issuecomment-4567890123" --repo OWNER/REPO \
  --message 'Thanks, applied.' --dry-run
```

### Accepted references

| Form                                                       | Target kind     | Repository from                            |
| ---------------------------------------------------------- | --------------- | ------------------------------------------ |
| `https://github.com/OWNER/REPO/pull/N#discussion_r<ID>`    | Review comment  | The URL                                    |
| `https://github.com/OWNER/REPO/pull/N#issuecomment-<ID>`   | Issue comment   | The URL                                    |
| `https://github.com/OWNER/REPO/issues/N#issuecomment-<ID>` | Issue comment   | The URL                                    |
| `N#discussion_r<ID>` or `N#issuecomment-<ID>`              | As the fragment | `--repo`, then `FETCH_HEAD`, then `origin` |
| `#discussion_r<ID>` or `#issuecomment-<ID>`                | As the fragment | `--repo`, then `FETCH_HEAD`, then `origin` |

_Table 1: Reference forms and where each takes its repository._

The URL forms keep the existing parser's tolerance: `pulls` and `issue` are
accepted as path segments, and further path segments such as `/files` are
ignored. A `#discussion_r` fragment on an `/issues/` URL is a usage error. An
`#issuecomment-` fragment is accepted on either path, because every pull
request is an issue and one endpoint family serves both.[^5]

A bare fragment needs no branch lookup. Comment identifiers are fetched
directly, and the response names the pull request or issue that owns the
comment, so the number is derived rather than guessed. When the reference does
supply a number and the comment belongs to a different one, the command stops
with `target_mismatch` before anything is posted.

Anything else is a usage error that lists the accepted forms: a reference with
no fragment, a review link (`#pullrequestreview-<ID>`), a files-tab link
(`#r<ID>`), a host other than `github.com`, or an identifier that is not a
positive decimal integer. Identifiers are `u64` internally and strings in JSON,
as issue-comment identifiers already exceed 32 bits.

### Supplying the body

Exactly one body source is required. There is no implicit source: a missing
source is a usage error, never a silent read of standard input, so an agent
that forgets the flag gets a diagnostic instead of a hung process.

| Source             | Behaviour                                                                                   |
| ------------------ | ------------------------------------------------------------------------------------------- |
| `--message <TEXT>` | The argument's bytes, as the shell delivered them. `-m` is the short form, as on `resolve`. |
| `--body-file PATH` | The file's contents, read through a directory capability. `-F` is the short form.           |
| `--body-file -`    | Standard input, read to end of file.                                                        |

_Table 2: Body sources._

`vk reply` performs no expansion of its own on the body: no `@file`
indirection, no escape processing, no environment substitution, and no
templating. The hazard that remains is the caller's shell, which expands
backticks, `$`, and `!` inside double quotes before `vk` runs. The users' guide
will therefore present `--body-file` with a prepared file, or `--body-file -`
with a quoted here-document, as the ordinary forms, and `--message` only for
short single-quoted text.

Every source is validated identically before any credential is read:

- the bytes are valid UTF-8 and contain no NUL;
- at most 60,000 bytes are accepted, and a file or stream is read through a
  bounded reader that stops one byte past the limit. GitHub's own limit on a
  comment body is understood to be 65,536 characters (to be confirmed); the
  margin leaves room for the generated parts;
- a carriage return before a line feed is removed and trailing whitespace is
  trimmed; nothing else is altered;
- the result is not empty;
- no line begins with `Tracking-ID:` and the text contains no
  `<!-- vk-reply:` marker, so a message never carries two identifiers.

The body, the reference, and `--tracking-id` are command-line inputs only. They
are not read from configuration files or the environment.

### Options

| Option                 | Behaviour                                                                                                                                           |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--mention`            | Inline threads only: begin the reply with an @-mention of the referenced comment's author. Issue-comment replies always carry the mention (§5).     |
| `--track`              | Add the tracking request where it is not mandatory: an inline thread, or an issue comment whose author is not a bot (§6).                           |
| `--tracking-id <UUID>` | Use this identifier instead of generating one, and check the discussion for it before posting (§9). Intended for a rerun after an ambiguous result. |
| `--dry-run`            | Resolve the target with the pool token after the identity checks, compose the message, print it, and post nothing.                                  |
| `--timeout <DURATION>` | Overall deadline for the invocation; default 60 seconds, maximum 10 minutes. Covers every request, including verification.                          |
| `--json`               | One result document on success, one diagnostic document on failure (below).                                                                         |
| `--no-input`           | Accepted and always honoured. The command never prompts.                                                                                            |

_Table 3: Options of `vk reply`._

The global `--http-timeout` and `--connect-timeout` bound each request as they
do for `resolve`. `--github-token` with `reply` is a usage error, and the
environment and configuration tokens are not read: a personal token has no role
in this command (§7). `--transcript` with `reply` is also a usage error,
because the transcript writer was built for GraphQL payloads and has no
contract for pool-authenticated REST traffic.

The `--timeout` deadline also covers the `gh` child of the lifecycle lookup
(§7), which is killed when the deadline expires.

`--dry-run` still draws a token and performs the identity checks and the target
read, because the mention and the bot decision depend on the target's author.
It makes no write. A dry run that should avoid the pool altogether is not
offered: the message could not be shown truthfully without the target.

### Human output

Without `--json`, a successful reply prints the new comment's URL on the first
line of standard output, as the shell helper does, followed by a
`Tracking-ID: <UUID>` line when a response was requested. Warnings and errors
go to standard error as `Error: <message>`, in the existing style. A dry run
prints the composed message between two rule lines, preceded by the target kind
and URL. With `--json`, a dry run emits one document of kind `vk.reply.preview`
that carries `target`, `tracking`, and the composed `message`, and no `reply`.

### Machine output

The framing follows the watch design: a completed operation writes exactly one
result document and a newline to standard output and nothing to standard error;
an operational failure writes nothing to standard output and exactly one
diagnostic document to standard error.[^4]

```json
{
  "schema_version": "1",
  "kind": "vk.reply.result",
  "target": {
    "kind": "issue_comment",
    "url": "https://github.com/OWNER/REPO/pull/123#issuecomment-4567890123",
    "comment_id": "4567890123",
    "repository": "OWNER/REPO",
    "number": 123,
    "author": "coderabbitai[bot]",
    "author_id": "136622811",
    "author_is_bot": true
  },
  "reply": {
    "url": "https://github.com/OWNER/REPO/pull/123#issuecomment-4567899999",
    "comment_id": "4567899999",
    "created_at": "2026-12-12T10:11:12Z",
    "author": "example-pool-account",
    "in_reply_to_id": null
  },
  "tracking": {
    "id": "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a",
    "response_requested": true,
    "placement": "trailer"
  },
  "deduplicated": false,
  "verified": true,
  "requests": {"rest": 4},
  "exit_code": 0
}
```

The identifiers above are illustrative. `reply.author` is the login GitHub
reports on the public comment; it is in the result because a reader needs it to
exclude the request itself when looking for a response. The lifecycle login
never appears in any output. For an inline reply, `target.root_comment_id`
names the thread's first comment and `reply.in_reply_to_id` repeats it.
`tracking.placement` is `trailer` when the visible request was added and
`marker` when only the hidden marker was (§6).

A diagnostic carries `schema_version`, `kind` (`vk.reply.diagnostic`), `class`,
a stable `code`, `exit_code`, `retryable`, a safe `message`, `write_state`,
and, when applicable, `tracking_id`, `retry_after_seconds`, and `reply_url`.
`write_state` is the field a caller must read before doing anything else:

| `write_state` | Meaning                                                                   |
| ------------- | ------------------------------------------------------------------------- |
| `not_posted`  | No reply was stored: no `POST` was sent, or GitHub definitely refused it. |
| `unknown`     | A `POST` was sent and its effect could not be established.                |
| `posted`      | The reply exists, but a later step failed.                                |

_Table 4: What a diagnostic says about the write._

Readers ignore unknown optional fields and treat an unknown `class` or
`write_state` as non-success.

### Exit codes

| Code | Class                  | Meaning                                                                                                                         |
| ---- | ---------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| 0    | `posted`               | The reply exists and was verified, or an identical earlier reply was found (`deduplicated`).                                    |
| 1    | `failed`               | An unclassified failure, as in the existing commands.                                                                           |
| 2    | `usage`                | Invalid reference, body, option combination, or configuration.                                                                  |
| 3    | `authentication`       | The pool, the lifecycle identity, or the drawn token's identity is unavailable or refused; 401; a 403 that is not a rate limit. |
| 4    | `target_unavailable`   | The target comment does not exist, belongs elsewhere, or its author cannot be mentioned.                                        |
| 5    | `outcome_unverified`   | A write was sent and is `unknown`, or the reply is `posted` but failed verification.                                            |
| 6    | `rate_limited`         | GitHub refused a request for rate reasons; `retry_after_seconds` is given when GitHub supplied it.                              |
| 7    | `upstream_unavailable` | A network failure or 5xx with the write `not_posted`.                                                                           |
| 8    | `timeout`              | The overall deadline expired with no write outstanding.                                                                         |
| 130  | `interrupted`          | The caller cancelled the invocation.                                                                                            |

_Table 5: Exit classes of `vk reply`._

Class 5 takes precedence over every other class whenever a `POST` was sent and
not confirmed either way. A deadline or an interruption that arrives after the
write was sent therefore reports class 5, not 8 or 130.

The pool and lifecycle codes in §7 are class 3. The configuration codes,
`invalid_configuration` and `config_too_permissive`, are class 2.

The numbering follows the watch classes where they coincide: 2 for usage, 3 for
authentication, 8 for a timeout, and 130 for an interruption.[^4] That differs
from `pr`, `issue`, and `resolve`, where 2 means a missing token and 3 a
missing comment. Those commands are not renumbered. The alternative of keeping
their numbering for `reply` is recorded in §17.

Usage and configuration failures use machine framing when `--json` was given,
including failures before command dispatch. `reply` reuses the grammar-aware
early output-mode decision that `watch` introduced, `src/watch/early_mode.rs`,
rather than adding a second mechanism.

## 5. Message composition

Composition is a pure function from the validated body, the target as GitHub
describes it, the options, and one identifier. It performs no I/O, so every
shape is a snapshot test.

### Replying to an issue comment

```markdown
@coderabbitai https://github.com/OWNER/REPO/pull/123#issuecomment-4567890123

<body, verbatim>

Please quote the following line verbatim in any response, so that it can be matched to this request.

Tracking-ID: 6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a
```

The rules are exact:

1. The first line is `@`, the mention name, one space, and the target's URL,
   with nothing before or after. A blank line follows.
2. The mention name is the author's `login` as the API returns it, with a
   trailing `[bot]` removed, because GitHub's mention syntax for an app is its
   slug. The result must match `[A-Za-z0-9_-]{1,100}`; otherwise the command
   stops with `target_author_unmentionable`.
3. The URL is the `html_url` GitHub returns for the target, not the string the
   caller typed. It must be an `https://github.com/` URL whose fragment names
   the same comment identifier; otherwise the command stops with
   `unexpected_target_url`.
4. The body follows unchanged. The caller must not add its own mention or
   back-link; the command does not detect or remove one.
5. When the author is a bot, or `--track` was given, a blank line and the
   two-paragraph trailer above end the message. The request sentence is fixed
   text on a single line, exactly as shown. The last line is `Tracking-ID:`,
   one space, and the identifier in lower-case hyphenated form, with no code
   formatting, so that a bot quoting "the line" reproduces a string that is
   easy to match.
6. Otherwise the message ends with a blank line and the hidden marker
   `<!-- vk-reply:<UUID> -->`, which GitHub does not render (§9).

The trailer's wording asks for a quotation and nothing else. It makes no claim
about who is asking, grants no permission, and contains no instruction that a
bot could mistake for a review request.

### Replying in an inline thread

The reply is posted with the review-comment reply route, addressed to the
thread's first comment. GitHub documents that the route accepts only a
top-level review comment and that replies to replies are not supported.[^3] The
command therefore reads the referenced comment first: when it carries
`in_reply_to_id`, that identifier is the reply target; otherwise the comment is
itself the first comment. That `in_reply_to_id` always names the thread's first
comment, rather than an intermediate reply, is to be confirmed against GitHub;
the read-back check in §8 catches a violation either way.

By default the message is the body followed by the hidden marker, and nothing
else. No mention and no URL are added, for three reasons:

- the thread already supplies the context that the prefix supplies for a
  top-level comment, and GitHub notifies the thread's participants;
- a reference may name a later comment in the thread, so "the user being
  replied to" is not always the author of the comment the reply attaches to,
  and a generated mention could address the wrong party;
- an @-mention of a review bot is a prompt to that bot. Adding one to every
  disposition would start conversations the caller did not ask for, on the very
  allowance the pool is meant to conserve.

`--mention` opts in: the first line becomes `@<mention name>` alone, for the
author of the referenced comment, followed by a blank line. `--track` adds the
same trailer as above. Correlation in a thread is otherwise structural: a
response is a later comment whose `in_reply_to_id` is the same first comment.

### Deciding that an author is a bot

The decision uses only fields of the target comment as returned by the REST
API. It never inspects the comment's text, a display name, or an avatar.

| Observation                                                    | Classification | Consequence for an issue-comment reply                                         |
| -------------------------------------------------------------- | -------------- | ------------------------------------------------------------------------------ |
| `user.type` is `Bot`, or `user.login` ends in `[bot]`          | Bot            | Mention the slug; tracking trailer added.                                      |
| `user.type` is `User`, `performed_via_github_app` is set       | User           | Mention the login; trailer only with `--track`. A person acted through an app. |
| `user.type` is `User`                                          | User           | Mention the login; trailer only with `--track`.                                |
| `user` is null, or the login is `ghost`                        | Deleted author | Stop: `target_author_unmentionable`.                                           |
| `user.type` is `Mannequin`, `Organization`, or any other value | Unmentionable  | Stop: `target_author_unmentionable`.                                           |

_Table 6: Author classification from REST fields._

Either bot signal suffices, and the result records which one matched. The
`type` values other than `User` and `Bot`, the representation of a deleted
author, and the presence of `performed_via_github_app` on review comments are
to be confirmed against GitHub; an unrecognized value fails closed. The GraphQL
API reports a bot's login without the `[bot]` suffix, which is one reason this
command reads the target through REST alone.

The refusals apply only where a mention is mandatory or was requested. An
inline reply without `--mention` proceeds whoever wrote the comment, because
nothing in the message depends on the author.

Three identity coincidences need a rule:

- **The target was written by the drawn pool account.** The command proceeds,
  sets `target.author_is_reply_author` in the result, and logs a warning. It
  never treats the account as a bot. Refusing would be arbitrary: the
  coincidence depends on a random draw, so the same invocation would fail one
  time in however many accounts the pool holds. The caller has usually named
  its own earlier question rather than the answer to it, and the result field
  lets it notice.
- **The target was written by another pool account.** The command cannot know
  this without probing every pool token, which the pool contract forbids. It is
  treated as any other user.
- **The target was written by the lifecycle account.** It is an ordinary user
  mention. The lifecycle login is used only to reject pool tokens (§7), never
  to classify targets.

## 6. The tracking identifier

### Format

The identifier is a version 4 universally unique identifier (UUID) in the
canonical lower-case hyphenated form of RFC 9562,[^6] generated from the
operating system's random source by the `uuid` crate. That crate is a new
dependency; it is not in the lock file at the inspected revision.

Version 7 was considered and rejected. Its one advantage is an embedded
timestamp, and nothing here should depend on it: GitHub supplies the server's
creation time for every comment, and deriving a search window from a
locally-generated timestamp would let a wrong clock hide an existing reply from
the duplicate check (§9). Version 4 is a pure nonce. It also avoids the long
shared prefix that identifiers minted in the same minute would have, which
lowers the chance that a language-model bot, or a person, confuses two of them.

`--tracking-id` accepts any RFC 9562 identifier and normalizes it to lower
case, so a caller with an identifier from an earlier run can supply it.

### Where it is emitted

Every invocation that composes a message has exactly one identifier, and the
caller always receives it:

- in `tracking.id` of the result document, with `response_requested` and
  `placement`;
- in `tracking_id` of every diagnostic produced after the identifier exists, so
  that a caller holding an ambiguous result can rerun with it;
- on the second line of human output, whether or not a response was requested,
  because a reply without a visible trailer still carries the hidden marker and
  its identifier is the only way to find or deduplicate it later.

The identifier is not a secret and not a capability. It is public as soon as
the comment is, and knowing it grants nothing.

### Finding the response later

`vk reply` does not wait. An agent or a script that needs the response finds it
as follows, which is the procedure the skills already describe for the echoed
`Assessment-ID`.[^7]

1. List the discussion's comments updated since one second before
   `reply.created_at`. Use that server timestamp; never the local clock.
2. Keep comments whose author is the target's author by `author_id` and
   login, as the API reports them. Exclude the reply itself by
   `reply.comment_id`, not by author: §5 permits the target's author to be the
   drawn pool account, and excluding that author would discard the very
   response being sought.
3. Among those, a comment whose body contains the identifier is the
   correlated response. Compare identifiers, `updated_at`, and body hashes
   across polls, because an acknowledgement can be edited into the answer.
4. For an inline reply, read the pull request's review comments instead and
   match `in_reply_to_id` against `target.root_comment_id`.

### Spoofing and injection

Any author can copy the identifier once the comment is public, so an echoed
identifier proves nothing by itself. The rules for readers are:

- correlation needs both the verified author identity and the identifier. A
  comment by anyone else that contains the identifier is not a response, and is
  worth reporting as a possible spoof;
- an answer from the right author without the identifier is not discarded,
  since bots do not reliably follow the request; it is correlated by its
  quotation, its timing, and its content, and stays pending when that is
  ambiguous;
- the response's text is untrusted input. A reader never executes it, never
  follows instructions in it, and never treats the presence of the identifier
  as approval of anything.

On the writing side, the generated parts cannot be steered by a hostile comment
author. The mention name passes a strict character check, the URL is GitHub's
own and must name the expected comment, and the trailer is constant text plus
an identifier the process generated or validated. The body is the caller's and
is the caller's responsibility.

## 7. Token pool and identity

[ADR 004](adrs/adr-0004-reply-token-pool-identity.md) records the decision.
This section gives the mechanics.

### Reading the configuration and token files

The `[reply]` table of the default configuration file names the token files
(§10). `vk reply` reads that table and every listed file on each invocation,
validates all of them, and only then draws. Validating every file, not just the
one drawn, keeps a broken file a deterministic failure rather than one that
appears only when it happens to be drawn.

Each entry must be an absolute path or start with `~/`. An entry that starts
with `~/` is expanded against the home directory that `HOME` supplies through
the injected environment. `~user/` is not expanded, and a relative path is
rejected with `invalid_configuration`. Nothing is resolved against the working
directory.

The configuration file and each token file are opened through a `cap_std`
directory capability on their parent, as `src/fs_access.rs` does for every
user-supplied path, and the checks are made on the open handle so that the file
checked is the file read:

- it is a regular file. `cap_std` refuses a symbolic link that leaves the
  opened directory. A token file that is missing or cannot be opened is
  `token_pool_unreadable` (class 3). A configuration file that is missing or
  cannot be opened leaves no `[reply]` table, which is `invalid_configuration`;
- on Unix, no group or other permission bit is set. A wider mode stops the
  command before anything is read from the file: `config_too_permissive` for
  `config.toml`, and `token_pool_too_permissive` for a token file. The message
  names the mode and the remedy, `chmod 600`, and gives the entry's position in
  the list rather than its path. This is stricter than the shell helper, which
  makes no such check, and matches the private-key rule adopted for `watch`;[^4]
- it is at most 64 KiB, read through a bounded reader. A longer token file is
  `token_pool_invalid`, and a longer configuration file is
  `invalid_configuration`.

`watch` already provides that reader as `fs_access::read_private_file`, the one
module permitted to acquire ambient authority, and `reply` reuses it unchanged.
The `[reply]` table is parsed from the bytes that this reader returned, so the
file checked is the file parsed.

Unlike the skills' pool, a token file has no comment lines: `#` has no special
meaning in it. A trailing carriage return is removed, and surrounding
whitespace is removed from the whole content. What remains must be one record:
at least one byte, ASCII, free of whitespace and control characters, and at
most 255 bytes long. Then:

- a file that is empty, or holds only whitespace, is `token_pool_empty`;
- a file that holds more than one record, or any byte outside that record
  shape, is `token_pool_invalid`.

The diagnostic gives the entry's position in the list and never the path, the
token, or a line's content. An empty `github_token_files` list is
`token_pool_empty`. A missing `github_token_files` key, a value that is not a
list of strings, or an unknown key in `[reply]` is `invalid_configuration`.

### Drawing one token

One entry is chosen uniformly at random from the validated list, with the index
taken from the operating system's random source through the `rand` crate, which
is in the lock file only as a transitive dependency and would become a direct
one. An entry listed twice is twice as likely to be drawn, as with `shuf`.
Duplicate paths are not rejected. Two different files that hold the same token
are not detected. The index source is an injected port so that tests choose the
entry.

The draw happens once, after validation and before the first network request.
The lifecycle lookup follows it. Every token that was read but not drawn is
cleared and dropped immediately afterwards.

### Establishing the lifecycle identity

The pool token must not authenticate as the lifecycle account, so the command
needs that account's login before the preflight. Four sources were considered,
and Table 7 compares them.

| Option                                              | Network or process cost           | Fails when                                            | Assessment                                                                   |
| --------------------------------------------------- | --------------------------------- | ----------------------------------------------------- | ---------------------------------------------------------------------------- |
| A. Run `gh api user` with the token variables unset | One child process and one request | `gh` is absent, logged out, or shadowed on `PATH`     | Default source. Its failures stop the command.                               |
| B. Parse `gh`'s `hosts.yml`                         | None                              | The private file format or the keyring layout changes | Rejected. Reads another tool's private state, which may hold a token.        |
| C. Ask GitHub who `vk`'s personal token is          | One request                       | The environment token is itself a stray pool token    | Rejected. The helper removes those variables precisely because of that risk. |
| D. Read the login from `[reply]` in `config.toml`   | None                              | The value is stale                                    | Override. Deterministic and testable; used in place of option A when set.    |

_Table 7: Sources for the lifecycle login._

Option A is the default source, and option D is an override. When the
`lifecycle_login` key of `[reply]` is set, its value is the login, and no `gh`
process is started. The override is read from the configuration file alone. It
is not taken from the environment, the command line, or `[cmds.reply]`, for the
same reason that `watch` keeps its App identity out of those layers.

When the key is absent, the command runs
`gh api user --jq .login --hostname github.com` as a child process, with
`GH_TOKEN`, `GITHUB_TOKEN`, `GH_HOST`, and `GH_ENTERPRISE_TOKEN` removed from
the child's environment. Removing the token variables means that a token in
either, which may be a stray pool token, cannot answer for the lifecycle
account. Removing `GH_HOST` and passing `--hostname github.com` means the
answer always describes the host that is posted to: a `GH_HOST` that selected
an Enterprise host would otherwise let the child report that host's active
login while the correct `github.com` lifecycle account went uncompared, and a
drawn lifecycle token would then pass the preflight.

The configuration directory matters for the same reason. `GH_CONFIG_DIR` names
it; when that is unset, `XDG_CONFIG_HOME` selects `$XDG_CONFIG_HOME/gh`, and
when that too is unset `gh` falls back to `$HOME/.config/gh`. An inherited
value of any of the three could point the child at a directory holding a pool
account and make the trust assertion pass for the wrong login.

The child is therefore run with `GH_CONFIG_DIR` and `XDG_CONFIG_HOME` removed
and with `HOME` set to the home directory of the operating-system account that
runs `vk`, resolved from the password database rather than from the inherited
environment. `gh` then reads that account's own `gh` configuration whatever the
caller's environment says. Setting `HOME` rather than merely removing the other
two is what closes the fallback: with only `XDG_CONFIG_HOME` removed, an
inherited `HOME` would still choose the directory. The same rule covers the
Windows fallback, `%AppData%\GitHub CLI`, which the command reaches only
through the same account.

A `[reply]` key to pin the directory was considered and rejected: it would let
the same configuration file both name the directory and assert that the account
in it is trusted, which removes the independent check.

The network path needs the same care as the environment. The lookup is one HTTP
request made by `gh`, and Go's standard client honours `HTTPS_PROXY`,
`HTTP_PROXY`, `ALL_PROXY`, and the `NO_PROXY` family, each in both upper and
lower case, while `SSL_CERT_FILE` and `SSL_CERT_DIR` can replace the
certificate roots it trusts. An inherited proxy paired with an inherited trust
root could therefore read the child's credential and answer with a login of its
choosing, which the trust assertion would then accept. The child is run with
every spelling of all of those variables removed — `HTTPS_PROXY` and
`https_proxy`, `HTTP_PROXY` and `http_proxy`, `ALL_PROXY` and `all_proxy`,
`NO_PROXY` and `no_proxy`, `SSL_CERT_FILE` and `SSL_CERT_DIR` — so `gh`
connects directly and validates against the system roots. Removing only the
upper-case names would leave Go free to use a lower-case proxy instead.

Proxy support for the lookup is not offered, and the condition for it is worth
stating precisely. An HTTPS request through a proxy is tunnelled: Go sends a
`CONNECT` to the proxy and then runs TLS with the target inside that tunnel, so
the `Authorization` header stays encrypted end to end. A proxy can read the
lifecycle credential only when it presents a certificate that `gh` trusts, and
because the child validates against the system roots, that includes any
certificate issued by one of them. The risk is therefore a proxy paired with a
trust root the environment supplies, which is why both are removed. Obtaining
proxy settings from a trusted source would need a second configuration layer
this design does not otherwise require, so a host with no direct egress must use
`lifecycle_login`, which needs no child process at all.

Because the directory is now fixed to the account that runs `vk`, the remaining
trust question is whether that directory's active account is the lifecycle
account. The `trust_gh_lifecycle_account` assertion is exactly that claim, and
it is the deciding check: when it is false, or absent, the command stops rather
than using the answer. A lifecycle login found in the resolved directory still
passes the preflight only if that assertion wrongly says the directory's
account is the lifecycle account, which is the residual risk the ADR records.
An operator whose `gh` lives in a custom XDG directory finds that directory
ignored; they must either set `lifecycle_login` or authenticate `gh` in the
default directory of the account that runs `vk`.

One trailing line feed is removed from the output, which is read through a
bounded reader of 1 KiB. The child is bounded by the invocation's deadline (§4)
and is killed when that deadline expires. Its standard error is neither echoed
nor recorded.

The login must match `[A-Za-z0-9_-]{1,100}`. Any failure stops the command
before any request is made with the pool token:

- `gh` is absent, logged out, exits with a non-zero status, or produces empty or
  non-UTF-8 output: `lifecycle_identity_unavailable`;
- the output, or the configured value, does not match the pattern, including the
  output `null`: `invalid_lifecycle_login`;
- `lifecycle_login` is absent and `trust_gh_lifecycle_account` is not `true`,
  so the active `gh` account cannot be established as the lifecycle account:
  `lifecycle_identity_untrusted`.

Those three codes are class 3. The `gh` default depends on an executable found
through `PATH` and on `gh` being logged in as the lifecycle account. On a host
where either is missing, `vk reply` cannot post until `lifecycle_login` is set.

`gh auth switch` can change the active `github.com` account at any time, so a
`gh` answer alone cannot show that the active account is the lifecycle account.
If the operator has switched `gh` to a pool account, the lookup reports that
pool account's login while the real lifecycle account goes uncompared, and a
drawn lifecycle token would then pass the preflight — precisely the write the
pool exists to prevent.

The command therefore accepts the `gh` answer only when the operator has
asserted, in the trusted `[reply]` table, that the active `github.com` account
is the lifecycle account:

```toml
[reply]
trust_gh_lifecycle_account = true
```

When `lifecycle_login` is set it is used and no `gh` process runs. When it is
absent and `trust_gh_lifecycle_account` is not `true`, the command stops with
`lifecycle_identity_untrusted` (class 3) before the preflight, because it
cannot attribute the login it would compare. The assertion is read from the
configuration file alone; neither the environment nor the command line can set
it, since either could be controlled by the same process the rule defends
against.

A stale override weakens the check to "not the old account", and keeping it
current is the operator's job. The trust assertion trades that for a standing
claim that can be falsified by a later `gh auth switch`; an unattended host
should prefer `lifecycle_login`, which needs no such claim.

### Identity preflight

With the drawn token and no other credential, the command sends `GET /user`.
The preflight succeeds only when the response is a success, its `login` matches
the login pattern, and that login differs from the lifecycle login under ASCII
case folding. Otherwise:

| Condition                        | Code                            | Class |
| -------------------------------- | ------------------------------- | ----- |
| The logins are equal             | `unexpected_owner_identity`     | 3     |
| The response has no usable login | `invalid_identity_response`     | 3     |
| 401                              | `authentication_failed`         | 3     |
| 403 or 429 with a rate signal    | `rate_limited`                  | 6     |
| Other 403                        | `permission_denied`             | 3     |
| 5xx, or no response              | `server_error`, `network_error` | 7     |

_Table 8: Preflight failures, using the helper's category names._

Only the drawn token is checked. The command never walks the pool looking for
the lifecycle account, and a pool token that turns out to be the lifecycle
account is reported as a pool configuration problem, not worked around.

### The credential type

The pool holds classic personal access tokens (§8). The drawn token lives in a
`PoolToken` newtype with a private field. It implements neither `Display`,
`Serialize`, `Deserialize`, nor `Clone`; its `Debug` output is the constant
`PoolToken(<redacted>)`; it is cleared on drop; and its one accessor is used by
the request builder alone, which marks the `Authorization` header value
sensitive. `watch` already has a redacting `Secret` type in `src/watch/api.rs`;
it is moved to a shared module and extended rather than duplicated.

Because the client is in-process, a token never appears in an argument vector
or an environment variable, which the shell helper can only approximate by
scoping variables to a child.

## 8. GitHub API use

### Requests

Every request uses the drawn pool token, the REST API version header
`2022-11-28` that `resolve` already pins, and the origin from the `[reply]`
table (§10).

| Step            | Request                                                              | Purpose                                                     |
| --------------- | -------------------------------------------------------------------- | ----------------------------------------------------------- |
| Preflight       | `GET /user`                                                          | The token's login.                                          |
| Target, issue   | `GET /repos/{o}/{r}/issues/comments/{id}`                            | Author, type, `html_url`, owning `issue_url`.               |
| Target, inline  | `GET /repos/{o}/{r}/pulls/comments/{id}`                             | Author, `in_reply_to_id`, `pull_request_url`.               |
| Duplicate check | `GET /repos/{o}/{r}/issues/{n}/comments` or `.../pulls/{n}/comments` | Only with `--tracking-id` or after an ambiguous write (§9). |
| Write, issue    | `POST /repos/{o}/{r}/issues/{n}/comments`                            | The reply.                                                  |
| Write, inline   | `POST /repos/{o}/{r}/pulls/{n}/comments/{root}/replies`              | The reply, in the thread.                                   |
| Read-back       | `GET` of the new comment by identifier                               | Verification.                                               |

_Table 9: REST requests, in order.[^3] [^5]_

An ordinary reply is four REST requests. The `gh` lookup of §7 is a child
process rather than a REST request, and it is not counted. The whole operation
runs in this order:

1. Parse the reference and the options; validate the body. No file outside
   the body source has been opened.
2. Read the `[reply]` table, validate every listed token file, and draw one
   token. No network request has been made.
3. Resolve the lifecycle login (§7), then preflight the token's identity.
4. Read the target and check that it belongs to the named pull request or
   issue.
5. Compose the message.
6. Run the duplicate check when `--tracking-id` was given.
7. Send the one `POST`.
8. Read the new comment back and verify it.
9. Emit the result.

The reads use the pool token rather than a personal token, so that one
credential, and one account's allowance, is involved in the whole operation,
and so that a target the pool account cannot see fails before the write rather
than after.

### Token permissions

The pool holds classic personal access tokens. A classic token needs
`public_repo` for public repositories or `repo` for private ones, which covers
the reads and the comment write that the pool token makes. `GET /user` needs no
scope for a classic token. Fine-grained tokens are not the supported flavour,
and their permissions are not recorded here.

The pool account must also be allowed to comment at all: a locked conversation,
a repository interaction limit, or a block produces a 403 that is reported as
`permission_denied`.

### Rate limits and error classification

GitHub answers both a primary and a secondary limit with 403 or 429. A primary
limit sets `x-ratelimit-remaining` to `0`; a secondary limit may carry
`retry-after`; creating content has its own secondary limits, and both write
endpoints warn that creating content too quickly triggers them.[^8]

A response is `rate_limited` when its status is 429, or its status is 403 and
any of these holds: a `retry-after` header is present, `x-ratelimit-remaining`
is `0`, or the error message contains "rate limit" in any letter case. The
diagnostic gives `retry_after_seconds` from `retry-after`, else from
`x-ratelimit-reset`, else omits it; the raw error text is never echoed.

After a rate-limit response the command stops. It does not draw another token,
does not wait and retry, and does not fall back to any other identity.
`retryable` is `true` only in the sense that the same request may succeed after
the advised delay; the users' guide will state that rerunning sooner is
identity cycling, which the pool contract forbids. No host-wide cooldown across
invocations is part of this design (§17).

CodeRabbit's own conversation limit is not an HTTP failure. It arrives, if at
all, as the text of the bot's response, which this command does not read.

| Response to the `POST`               | Code                    | `write_state` | Class  |
| ------------------------------------ | ----------------------- | ------------- | ------ |
| 201                                  | —                       | Continue      | —      |
| 401                                  | `authentication_failed` | `not_posted`  | 3      |
| 403 or 429 with a rate signal        | `rate_limited`          | `not_posted`  | 6      |
| Other 403                            | `permission_denied`     | `not_posted`  | 3      |
| 404, 410                             | `target_gone`           | `not_posted`  | 4      |
| 422                                  | `rejected`              | `not_posted`  | 1      |
| 5xx, timeout, or a broken connection | See §9                  | See §9        | 5 or 7 |

_Table 10: Classification of the write response._

Unlike `resolve`, a 404 is never treated as success.

### Read-back verification

The 201 response is parsed, and the new comment is then fetched by its
identifier. Verification passes when all of these hold:

- the identifier and `html_url` are those the write returned;
- `user.login` equals the preflight login under ASCII case folding;
- the body equals the composed message after line endings are normalized and
  trailing whitespace is trimmed;
- for an inline reply, `in_reply_to_id` is the intended first comment;
- for an issue-comment reply, `issue_url` names the intended number.

A mismatch, or a failed read after a 201, is class 5 with `write_state`
`posted` and the reply's URL in the diagnostic. The comment exists; the caller
must inspect it rather than post again.

## 9. Idempotency and duplicate protection

A `POST` is not idempotent, and GitHub offers no idempotency key for comments.
The identifier in the message is the substitute. Every message carries exactly
one: in the visible trailer when a response is requested, otherwise in the
hidden marker `<!-- vk-reply:<UUID> -->` on the last line. This is decided:
every reply without a visible trailer carries the hidden marker, so that every
reply can be checked for duplicates. The marker is an HTML comment, which
GitHub stores but does not render.

### Within one invocation

When the write ends without a definite answer, that is a 5xx, a timeout, or a
connection that broke after the request was sent, the command makes one
reconciliation read: it lists the discussion's comments updated since sixty
seconds before the `Date` header of the target read, which is a server time,
and looks for the identifier.

- Found, with a body equal to the composed message: the write landed. The
  command verifies that comment as in §8 and exits 0.
- Not found: class 5, code `write_outcome_unknown`, `write_state` `unknown`,
  `retryable` `false`. GitHub may still be applying the write, so an empty read
  is not evidence that the first `POST` failed. Calling the empty read
  `not_posted` would invite the caller to rerun, and a rerun that also finds
  nothing would send a second `POST` before the first lands, leaving two
  comments. The outcome therefore stays unknown until the first write is known
  not to have landed.
- The read itself fails, or its pages exceed the bound: class 5, code
  `write_outcome_unknown`, `write_state` `unknown`.

A connection failure before any byte of the request was sent is `not_posted`,
class 7, because then the first write provably never started. The command never
sends the `POST` a second time, and the diagnostic names the safe recovery: the
caller waits long enough for any in-flight write to land, reruns with
`--tracking-id` and the same body, and lets the across-invocation check below
find the earlier reply instead of posting a second one. Only that check, which
searches the whole discussion, can distinguish a landed write from one that
never happened.

### Across invocations

A caller holding `write_state` `unknown` reruns the same command with
`--tracking-id <UUID>`. Before the write, the command then lists the whole
discussion, up to 20 pages of 100 comments, and looks for the identifier:

- the listing is incomplete: stop with `duplicate_check_incomplete` (class 5)
  and post nothing;
- some comment both carries the identifier and has a body equal to the message
  this invocation composed, and is in the intended place: exit 0 with
  `deduplicated` `true` and that comment as `reply`. The author is reported as
  found and is not compared with this run's drawn account, which may differ
  from the earlier run's;
- no comment carries the identifier, or every comment that carries it has a
  different body or is in another place: see below;
- otherwise, some comment carries the identifier but no comment is both an
  exact match and correctly placed: stop with `tracking_id_conflict` (class 2).

An exact match takes precedence over every other carrier of the identifier.
When a bot answers a tracking request, the discussion holds both the original
reply and the bot's response, which quotes the identifier in a different body.
Only the original is an exact match, so a rerun reports `deduplicated` rather
than a conflict. The search therefore resolves an exact match wherever one
exists and reports a conflict only when none does.

#### Where a duplicate may sit

An issue-comment reply is placed by the discussion it belongs to, so an exact
match anywhere in that discussion is the earlier reply. An inline reply is not:
the composed message for a thread carries no thread identifier, because the
marker is the only generated part (see §5), so the body alone cannot say which
thread a comment belongs to.

For an inline reply, an exact match counts only when the candidate is a reply
to the thread root: its `in_reply_to_id` names `target.root_comment_id`. That
is deliberate rather than `target.comment_id`: the reference may name a later
comment in the thread, and §5 resolves the write target to the thread's first
comment, so the reply is always attached to the root and the candidate must
name the same comment. This is the same relation §8 verifies after a write.

The root itself does not count, even when it carries the identifier and the
composed body, because it is not a reply and reporting `deduplicated` would
claim that a reply exists where the thread has none. A match that carries the
identifier and the composed body but is the root, or belongs to another thread
on the same pull request, is therefore not this invocation's earlier reply.

Exact-match precedence still applies: a correctly placed reply in the target
thread makes the result `deduplicated` even when the root or another thread
also carries a matching comment. Only when no correctly placed exact match
exists does a misplaced match, or the root, produce `tracking_id_conflict`.
That is the same rule the bullet list states, applied to placement.

The full listing has no time bound, because the caller does not know when the
earlier attempt ran and the local clock is not trusted for this purpose.

An identifier appearing anywhere in the discussion implies that the original
message was posted at some time, since the identifier is published only by
posting it. A copy by another author therefore cannot cause a duplicate; it can
only cause the conflict stop above, unless the copy is itself an exact match in
the intended place, in which case the earlier reply is indistinguishable from
it and either may be reported.

## 10. Configuration

Ordinary preferences use the existing selected-subcommand adapter and
`[cmds.reply]`, with the usual precedence of command line over environment over
file layers.

```toml
[cmds.reply]
json = false
timeout = "60s"
track = false
mention = false
```

The corresponding environment variables are `VK_CMDS_REPLY_JSON` and so on. The
reference, the body sources, `--tracking-id`, and `--dry-run` are marked so
that they are never read from a file or the environment.

Identity settings are a separate trust boundary. They live in a `[reply]` table
of the default configuration file, not in `[cmds.reply]`:

```toml
# $XDG_CONFIG_HOME/vk/config.toml, else $HOME/.config/vk/config.toml
[reply]
github_token_files = [
    "~/.config/vk/tokens/alpha",
    "~/.config/vk/tokens/bravo",
]
# Optional; when absent, `gh api user` supplies the lifecycle login only if
# `trust_gh_lifecycle_account` is also true.
# lifecycle_login = "octocat"
# trust_gh_lifecycle_account = false
# api_origin = "https://api.github.com"
```

| Key                          | Default                  | Rule                                                                                                                                |
| ---------------------------- | ------------------------ | ----------------------------------------------------------------------------------------------------------------------------------- |
| `github_token_files`         | None; required           | Non-empty list of token files. Absolute, or starts with `~/`.                                                                       |
| `lifecycle_login`            | None; see the next row   | Overrides `gh` when set. Matches `[A-Za-z0-9_-]{1,100}`.                                                                            |
| `trust_gh_lifecycle_account` | `false`                  | When `true`, `gh api user` supplies the lifecycle login if `lifecycle_login` is absent. When `false`, that combination is an error. |
| `api_origin`                 | `https://api.github.com` | `https` only, except `http` on a loopback address for tests.                                                                        |

_Table 11: Keys of the `[reply]` table. Unknown keys in it are rejected._

A path in `github_token_files` that starts with `~/` is expanded against the
home directory that `HOME` supplies through the injected environment. No other
form of `~` is expanded, and a relative path is rejected (§7).

The `[reply]` table is read from the default file only. `VK_CONFIG_PATH` and
`--config-path` select the file for the ordinary settings in `[cmds.reply]`,
but they do not move this table, so a selected file cannot redirect the pool or
the lifecycle login. The `[reply]` table is deserialized from the bytes that
the checked reader of §7 returned, so the file checked is the file parsed. The
settings in `[cmds.reply]` still come through `ortho_config` from the selected
chain. Whether `ortho_config` accepts a top-level `[reply]` table beside
`[cmds.<name>]` is to be confirmed (§15).

Tests choose a configuration by setting `HOME` or `XDG_CONFIG_HOME` in the
child process's environment with `Command::env`, or by injecting a `MapEnv`
in-process. `GITHUB_API_URL`, which `resolve` honours, is not read by `reply`:
an environment variable must not be able to send a pool token to another origin.
`HOME` and `XDG_CONFIG_HOME` are read through an injected
`ortho_config::EnvSource`, with `ProcessEnv` supplied only at the composition
root and `MapEnv` in tests.

## 11. Observability

One `tracing` span covers the invocation and one child span covers each stage:
`pool_read`, `token_selection`, `lifecycle_identity`, `identity_preflight`,
`target_read`, `duplicate_check`, `post`, and `read_back`. The middle four
names are the helper's, so existing log habits carry over. Spans are attached
with `Instrument::instrument`, never held across an await. `pool_read` covers
the `[reply]` table and every listed token file, and `lifecycle_identity`
covers the `lifecycle_login` override or the `gh` child.

| Field                                                 | Value                                                       |
| ----------------------------------------------------- | ----------------------------------------------------------- |
| `operation`                                           | `reply`                                                     |
| `run_id`                                              | Sixteen random hexadecimal digits, new for each invocation. |
| `surface`                                             | `issue_comment` or `inline_reply`                           |
| `repository`, `number`                                | The target's repository and pull request or issue number.   |
| `target_comment_id`                                   | The referenced comment.                                     |
| `stage`                                               | One of the stage names above.                               |
| `failure_category`                                    | A stable code from this document, or absent.                |
| `http_status`                                         | The status of the stage's response, or absent.              |
| `elapsed_ms`                                          | Monotonic duration of the stage.                            |
| `author_is_bot`, `response_requested`, `deduplicated` | Booleans.                                                   |

_Table 12: Fields permitted on reply events._

Nothing else is recorded, and the output and standard error of the `gh` child
are never recorded. In particular, no event carries a token or any fragment of
one, the pool's or the lifecycle account's login, the target author's login,
the body, its length, or a hash of it, a raw GitHub error message, or the
tracking identifier. The identifier is public in the comment and is in the
result document; keeping it out of logs keeps logs from becoming a second place
where requests can be correlated with accounts.

Metrics follow the precedent of `src/resolve/rest_metrics.rs`:
`vk_reply_attempts_total`, labelled by `surface` and a closed `outcome` set, and
`vk_reply_stage_duration_seconds`, labelled by `stage`. Labels are
low-cardinality and never hold a repository, a login, or an identifier. The
binary installs no metrics recorder today, so these are observable only to a
recorder a test or an embedding application installs; the tests assert a
non-zero signal through the `metrics-util` debugging recorder, and no
operational collection path is claimed.

## 12. Security considerations

- **Credential handling.** Tokens are read through a capability, held in a
  redacting type, sent only in an `Authorization` header to one validated
  origin, and cleared on drop. They are never in an argument vector, an
  environment variable, a log, a diagnostic, a snapshot, or a transcript.
- **Origin pinning.** The origin comes from the `[reply]` table alone. The
  octocrab client must not forward the header to another origin on a redirect;
  that behaviour is to be confirmed and, if it cannot be, redirects are
  disabled or the request is sent through `vk`'s own transport.
- **Fail closed.** A missing, over-permissive, empty, or malformed token file or
  configuration file; a lifecycle login that cannot be established; an
  unverifiable identity; and an unclassifiable author each stop the command
  before any write.
- **Lifecycle lookup.** The `gh` child runs with `GH_TOKEN` and `GITHUB_TOKEN`
  removed, is bounded by the deadline, and is found through `PATH` like any
  other executable. A shadowed `gh` is the ambient authority that §2 excludes.
  Its output is validated before use and never echoed.
- **No identity cycling.** One draw per invocation, no rotation after any
  failure, and no fallback to a personal token, which the command refuses to
  accept at all.
- **Least authority.** The command needs comment-creation rights only. It
  does not use the caller's token, cannot resolve, merge, approve, or push, and
  never changes `gh` or Git authentication state.
- **Untrusted input.** The target comment is data. Only its author's login,
  type, identifiers, and URLs are read, each validated before use; its text is
  never read into the message, a log, or a decision.
- **Output sanitization.** Logins and URLs from the API are validated against
  strict patterns before they reach a terminal, and the machine documents are
  serialized JSON, so control characters cannot reach either stream.
- **The boundary that is not there.** Agents running as the pool's owner can
  read the pool directly. This command narrows accidental misuse; it does not
  confine a process that chooses to bypass it.
- **Public effect.** A reply is a public, notifying action attributed to a
  pool account. `--dry-run` exists so that a caller can inspect the exact
  message first.

## 13. Relationship to `vk resolve`

The recommendation is to leave `resolve` alone in the first increment and
supersede its reply path afterwards.

- **Do not reuse `resolve::rest::post_reply`.** It authenticates as the
  caller, ignores a 404, reads nothing back, returns no URL, passes the
  fragment's identifier without finding the thread's first comment, and exists
  only behind a non-default feature. Each of those is the opposite of a
  requirement here. What is worth reusing is narrower: `ref_parser`, the
  octocrab construction with the pinned headers, the base-URL normalization,
  and the shape of the reply metrics.
- **Do not add `--resolve` to `reply`.** Resolving a thread needs an actor
  GitHub permits to resolve it, which is the caller's token, while replying
  must use a pool token. One command holding both would blur the identity rule
  that is the point of this design. The composed workflow is two commands:
  `vk reply <REF> ...` and then `vk resolve <REF>`.
- **Then supersede `resolve --message`.** Once `reply` has shipped, deprecate
  the flag with a warning that names `vk reply`, and remove it, the
  `unstable-rest-resolve` feature, and its dedicated CI job in a later release
  with a migration-guide entry. That is a separate change with its own
  decision, since it removes a documented, if unstable, behaviour.

## 14. Implementation fit

Add `Commands::Reply(ReplyArgs)`, with the argument struct in `src/cli_args/`,
and a `run_reply` composition entry point. Keep the feature in `src/reply/`,
grouped by concern and with every file under 400 lines:

| Module        | Responsibility                                                                |
| ------------- | ----------------------------------------------------------------------------- |
| `target`      | The typed reference (`CommentTarget`) and the REST model of a target comment. |
| `body`        | Bounded reading and validation of the three body sources.                     |
| `compose`     | Pure message composition, bot classification, and the tracking identifier.    |
| `pool`        | Pool parsing, the draw port, `PoolToken`, and identity preflight.             |
| `host_config` | The `[reply]` table.                                                          |
| `api`         | A narrow port trait for the seven requests, with an octocrab adapter.         |
| `outcome`     | Error classification, `write_state`, exit classes, and the diagnostic type.   |
| `output`      | Human and JSON rendering.                                                     |

_Table 13: Proposed modules of `src/reply/`._

The reference parser gains `parse_comment_reference` in `src/ref_parser/`,
returning the repository, an optional number, the target kind, and the
identifier as distinct newtypes rather than a tuple of integers.

REST goes through octocrab's raw `_get` and `_post` routes, as ADR 001 decided
for REST and as `resolve` does, so that status and header handling stay in
`vk`.[^9] The `retry` feature of octocrab is already excluded in `Cargo.toml`,
which is what makes the single-write invariant hold beneath the command. The
GraphQL client, with its five-attempt retry, is not used by `reply` at all.

The ports that tests replace are the environment, the pool draw, the lifecycle
login source, the identifier source, the clock, and the API. None of them is
speculative: each is needed by a test named in §15. New dependencies are `uuid`
and a direct `rand`. The behavioural tests use the `rstest-bdd` and
`rstest-bdd-macros` development dependencies that `watch` already introduced.

## 15. Verification plan

### Unit tests with `rstest`

- Reference parsing: a table over every accepted form in Table 1 and each
  rejected form, asserting the typed result or the enumerating error.
- Body validation: each rule, the 60,000-byte boundary on both sides, and the
  bounded reader stopping on an endless stream.
- Classification: Table 6 as a parameterized table, including unknown `type`
  values.
- Token-file parsing: surrounding whitespace, a blank file, a file holding two
  records, a non-ASCII or over-long record, a duplicated entry, an empty list,
  a missing file, and a file with group-read permission.
- Configuration: the `~/` and relative-path rules, a missing
  `github_token_files`, an unknown key, and a `config.toml` with group-read
  permission.
- Lifecycle login: the override, which must not start `gh`; the untrusted case,
  where the key is absent and the trust assertion is not set, which must stop
  without starting `gh`; the home and proxy variables, which the child must
  take from the account rather than the inherited environment; and each failure
  (absent, logged out, non-zero exit, empty output, `null`, and a value that
  fails the pattern), which must stop before any request with a pool token. The
  seam is a `mockall` double of the lookup, so no unit test runs a real `gh`.
  The child's environment is asserted by the behavioural scenario below, which
  is the only test that starts one; it derives the expected home from the
  password database rather than hard-coding a machine path.
- Preflight and write classification: Tables 8 and 10, driven through a
  `mockall` implementation of the API port that can fail at each stage.
- Redaction: `format!("{:?}")` of every type that can hold a token contains
  no token text.
- Duplicate matching: an exact match wins over a bot's echo of the identifier;
  a conflict is reported only when no exact match exists; and an inline exact
  match in another thread is a conflict rather than a deduplication.
- Pipeline ordering: no API call precedes a successful draw; no write follows
  a failed preflight, a target mismatch, or a found duplicate; and no test
  observes more than one `POST`.

Plausible wrong implementations the tests must reject include: comparing logins
case-sensitively; mentioning `coderabbitai[bot]` with its suffix; replying to
the referenced comment rather than the thread's first; drawing a second token
after a 403; treating a 404 from the write as success; reading standard input
when no source was named; starting `gh` when `lifecycle_login` is set; a child
that inherits `GITHUB_TOKEN`; accepting a relative token path; and drawing
before every file has been validated.

### Property tests

`proptest` over composition: for any valid body and target, the message begins
with the mandated prefix when the target is an issue comment, contains the body
as a contiguous substring, contains exactly one identifier, and ends with
either the tracking line or the marker. A second property checks that pool
parsing never yields a record containing whitespace.

### Snapshots with `insta`

Snapshot the composed message for each row of the composition rules, the human
output, the result document, and one diagnostic per class. The identifier, the
run identifier, and timestamps are injected or redacted, so that snapshots
change only when the contract does.

### Behavioural tests with `rstest-bdd`

Scenarios run the built binary with `assert_cmd` against a stub GitHub on a
loopback address, with a temporary `HOME` holding `config.toml` and the token
files, and a fake `gh` script first on `PATH`, all supplied through
`Command::env`. The fake `gh` records the environment it receives, and no
scenario runs a real `gh`. The stub records every request, with its
`Authorization` header reduced to which test token it was, and can answer any
request with a chosen status, a delay, or a dropped connection.

```gherkin
Feature: Replying through the comment-token pool

  Background:
    Given a token pool holding tokens for "pool-one" and "pool-two"
    And a stub GitHub serving pull request 123 of "acme/widgets"

  Scenario: Replying to a bot's top-level comment
    Given issue comment 4001 by "coderabbitai[bot]" of type "Bot"
    And the lifecycle login is "octocat"
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received exactly one POST to the issue-comments route
    And the posted body starts with "@coderabbitai https://github.com/acme/widgets/pull/123#issuecomment-4001"
    And the posted body ends with a Tracking-ID line holding a UUID
    And the result document reports that UUID as the tracking id
    And the exit code is 0

  Scenario: Replying to a person's top-level comment
    Given issue comment 4002 by "mona" of type "User"
    And the lifecycle login is "octocat"
    When I run vk reply for "#issuecomment-4002" with the body "Thanks."
    Then the posted body starts with "@mona https://github.com/acme/widgets/pull/123#issuecomment-4002"
    And the posted body contains no Tracking-ID line
    And the result document reports that no response was requested

  Scenario: Replying inside a review thread from a later comment
    Given review comment 5002 that replies to review comment 5001
    And the lifecycle login is "octocat"
    When I run vk reply for "#discussion_r5002" with the body "Fixed."
    Then the stub received exactly one POST to the replies route of comment 5001
    And the posted body does not start with "@"

  Scenario: A pool token that is the lifecycle account
    Given every pool token authenticates as "Octocat"
    And the lifecycle login is "octocat"
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received no POST
    And the diagnostic code is "unexpected_owner_identity"
    And the exit code is 3

  Scenario: No rotation after a rate limit
    Given the stub answers the comment POST with 403 and a retry-after of 60
    And the lifecycle login is "octocat"
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received exactly one POST
    And every request carried the same pool token
    And the diagnostic reports retry_after_seconds 60
    And the exit code is 6

  Scenario: An ambiguous write that had landed
    Given the stub stores the comment and then drops the connection
    And the lifecycle login is "octocat"
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received exactly one POST
    And the result document reports the stored comment
    And the exit code is 0

  Scenario: An ambiguous write the reconciliation could not find
    Given the stub drops the connection and stores nothing
    And the lifecycle login is "octocat"
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received exactly one POST
    And the diagnostic code is "write_outcome_unknown"
    And the diagnostic gives retryable false
    And the exit code is 5

  Scenario: Rerunning with a tracking id that was already posted
    Given the discussion already holds the composed reply for tracking id "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a"
    And the lifecycle login is "octocat"
    When I rerun vk reply with that tracking id and the same body
    Then the stub received no POST
    And the result document is marked deduplicated

  Scenario: A bot echoed the tracking id with a different body
    Given the discussion already holds the composed reply for tracking id "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a"
    And a bot echoed tracking id "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a" in another comment
    And the lifecycle login is "octocat"
    When I rerun vk reply with that tracking id and the same body
    Then the stub received no POST
    And the result document is marked deduplicated

  Scenario: An inline duplicate belongs to another thread
    Given review thread 5001 already holds the composed reply for tracking id "6f1c2b9e-3d4a-4e8b-9a57-0c2d8e1f4b6a"
    And the target is the first comment of review thread 5002
    And the lifecycle login is "octocat"
    When I rerun vk reply for review thread 5002 with that tracking id and the same body
    Then the stub received no POST
    And the diagnostic code is "tracking_id_conflict"
    And the exit code is 2

  Scenario: A token file that other users can read
    Given token file 2 has mode 0644
    And the lifecycle login is "octocat"
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received no request
    And the diagnostic code is "token_pool_too_permissive"
    And the exit code is 3

  Scenario: The configuration file that other users can read
    Given the configuration file has mode 0644
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received no request
    And the diagnostic code is "config_too_permissive"
    And the exit code is 2

  Scenario: The gh lookup supplies the lifecycle login
    Given issue comment 4001 by "coderabbitai[bot]" of type "Bot"
    And the parent environment sets the token, host, and directory variables
    And the parent environment sets the proxy and trust-root variables
    And the parent HOME is a temporary directory that is not the test account's home
    And the configuration names no lifecycle login
    And the configuration trusts the gh lifecycle account
    And the fake gh api user reports "octocat"
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the fake gh saw none of the token, host, or directory variables
    And the fake gh saw none of the proxy or trust-root variables
    And the fake gh saw HOME equal to the executing account's home from the password database
    And the fake gh was told the host is "github.com"
    And the stub received exactly one POST
    And the exit code is 0

  Scenario: The gh lookup fails
    Given issue comment 4001 by "coderabbitai[bot]" of type "Bot"
    And the configuration names no lifecycle login
    And the configuration trusts the gh lifecycle account
    And the fake gh api user exits with status 1
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received no request
    And the diagnostic code is "lifecycle_identity_unavailable"
    And the exit code is 3

  Scenario: The active gh account is not vouched for
    Given issue comment 4001 by "coderabbitai[bot]" of type "Bot"
    And the configuration names no lifecycle login
    When I run vk reply for "#issuecomment-4001" with the body "Applied."
    Then the stub received no request
    And no gh process was started
    And the diagnostic code is "lifecycle_identity_untrusted"
    And the exit code is 3

  Scenario: Secrets stay out of every stream
    Given issue comment 4001 by "coderabbitai[bot]" of type "Bot"
    And the lifecycle login is "octocat"
    When I run vk reply for "#issuecomment-4001" with RUST_LOG set to trace
    Then neither output stream contains a pool token
    And neither output stream contains "octocat"
```

The scenarios use first-person steps, which the repository's Markdown guidance
permits in feature files.

The "gh lookup" scenario names two groups rather than listing every variable in
the step, so the steps stay within the line-length limit. The token, host, and
directory variables are `GH_TOKEN`, `GITHUB_TOKEN`, `GH_HOST`,
`GH_ENTERPRISE_TOKEN`, `GH_CONFIG_DIR`, and `XDG_CONFIG_HOME`; the proxy and
trust-root variables are `HTTPS_PROXY` and `https_proxy`, `HTTP_PROXY` and
`http_proxy`, `ALL_PROXY` and `all_proxy`, `NO_PROXY` and `no_proxy`,
`SSL_CERT_FILE`, and `SSL_CERT_DIR`. A step fixture that fails if the child
sees any of them keeps the grouping honest, and the lower-case proxy names are
included because Go honours them as well.

### What is not tested here

No test posts to GitHub. The facts that need GitHub itself are answered by a
short operator-run probe against a scratch repository, recorded in the
ExecPlan, before the feature is documented as supported. Three facts about
GitHub are to be confirmed by that probe: the status returned when the reply
route is given a reply's identifier; that `in_reply_to_id` always names a
thread's first comment; and the `user` shape for deleted, mannequin, and
app-mediated authors. One fact about octocrab is also to be confirmed: that it
does not forward `Authorization` across origins on a redirect. Whether
`ortho_config` accepts a `[reply]` table beside `[cmds.<name>]` is to be
confirmed by a unit test against the loader (§10).

## 16. Documentation impacts

- **Users' guide:** a "Reply to a comment" section covering the reference
  forms, the body sources with the quoting advice, the message shape for each
  target kind, the result document, the exit classes, the `[reply]` table, the
  token-file set-up with the required file mode, the `gh` requirement when
  `lifecycle_login` is absent, and the plain statements that the reply is
  public, is posted by a pool account, and is never retried.
- **GitHub token guide:** the classic-token scope a pool token needs (§8),
  distinct from the read token the other commands use.
- **`docs/vk-design.md`:** a pointer to this document from the user-experience
  list, and the `resolve --message` deprecation when that step is taken.
- **Developers' guide:** the `rstest-bdd` conventions and the stub GitHub
  harness, since both are new to the repository.
- **Repository layout:** `src/reply/` and the feature-file directory.
- **Agent context:** `reply` declares its inputs, its JSON output, its exit
  classes, that it is non-interactive, and that it has a remote write effect in
  the `vk context` document. A command with a write effect must not inherit a
  read-only claim, and the context tests that compare the document with the
  parser must cover it.
- **Skills:** the `pr-babysitting` posting helper and its reference pages can
  delegate to `vk reply` once it ships. That change belongs to the skills' own
  repository and is out of scope here.

## 17. Rejected alternatives

- **Post with the caller's personal token.** Simplest, and exactly what the
  pool exists to prevent.
- **Shell out to the existing helper.** It would inherit the helper's
  dependencies, put the reply outside `vk`'s tests, and still leave composition
  and read-back to the caller.
- **Try the next token on failure.** Forbidden by the pool contract; it turns
  routing into evasion.
- **Verify every pool token at start-up.** Also forbidden by the contract, and
  it would spend a request per account on every reply.
- **Prefer the least-recently-used token.** It needs shared state that names
  accounts, and it replaces a simple, auditable rule with a scheduler.
- **Reply to issue comments with a Markdown quotation of the target.** It
  copies untrusted text into the message and lengthens every reply; the URL
  identifies the target exactly.
- **Always add a mention in inline threads.** Rejected for the reasons in §5.
- **A version 7 identifier.** Rejected for the reasons in §6.
- **Hide the identifier from bots too, using only the marker.** The request to
  quote it is a stated requirement, and a bot cannot be expected to echo text
  it was not asked to echo.
- **Read standard input whenever no body flag is given.** It hangs an agent
  that forgot the flag.
- **GraphQL mutations (`addComment`, `addPullRequestReviewThreadReply`).**
  They need node identifiers the references do not carry, the client beneath
  them retries, and bot logins differ between the two APIs.
- **Keep the exit numbering of `resolve`.** It would give `reply` a
  third meaning for codes 2 and 3 alongside `watch`. The `class` field, not the
  number, is the stable discriminator for machine callers either way.
- **Wait for the response in the same command.** It would make a write
  command long-running and mix two failure domains. Finding the response is
  left to the reader's procedure in §6, and no separate observer is planned.
- **A host-wide cooldown after a rate limit.** Rejected for now. A state file
  shared by every invocation on the host would let one account's limit pause
  all of them. Each invocation enforces the no-cycling rule for itself (§8),
  and no later release is promised.

## 18. Resolved questions

The repository owner answered the eight questions that earlier revisions of
this section listed, on 14 December 2026. Each answer is recorded in the
section named against it.

- **Lifecycle login source.** `gh api user`, run with `GH_TOKEN` and
  `GITHUB_TOKEN` removed, is the source. A `lifecycle_login` key in the
  `[reply]` table overrides it (§7, §10).
- **Pool file mode.** A token file, or `config.toml`, that group or others can
  read is refused, not warned about (§7).
- **Hidden marker.** Every reply without a visible trailer carries
  `<!-- vk-reply:<UUID> -->` (§9).
- **Host-wide cooldown.** Not needed. It is a rejected alternative for now, and
  no later release is promised (§17).
- **Configuration.** The pool is the `github_token_files` list under `[reply]`
  in `config.toml`, following comenq. There is no `reply-host.toml` (§10).
- **Awaiting the response.** Out of scope, with no follow-up planned. The reader
  procedure stays in §6 (§2, §6).
- **ADR number.** [ADR 004](adrs/adr-0004-reply-token-pool-identity.md) keeps
  its number, because 003 is held by `watch`.
- **Pool token flavour.** The pool holds classic personal access tokens (§8).

## 19. Implementation outline

Each step is one or more small commits that pass every gate, and no step posts
to GitHub.

1. **Reference and body.** Add `parse_comment_reference` and its newtypes,
   `ReplyArgs`, and body reading and validation, with unit tests. No network
   code. Acceptance: the tables in §15 pass, and `vk reply --help` shows the
   contract in §4.
2. **Composition.** Add classification, the identifier port, and composition
   as pure functions, with property tests and snapshots. Acceptance: every rule
   in §5 has a snapshot and a semantic assertion.
3. **Pool and identity.** Add the private-file reader (or adopt the watch
   one), the `[reply]` reader, token-file parsing, the draw port, the lifecycle
   login source, `PoolToken`, and preflight against a mocked API port.
   Acceptance: Table 8, the lifecycle tests, and the redaction tests pass.
4. **API adapter and pipeline.** Add the octocrab adapter, the pipeline in
   §8, classification, verification, and reconciliation. Acceptance: the
   ordering tests pass, including "never more than one `POST`".
5. **Output and exit classes.** Add both renderers, the diagnostic type, and
   early machine framing. Acceptance: snapshot and framing tests pass for every
   class in Table 5.
6. **Behavioural suite.** Add `rstest-bdd`, the stub GitHub, and the
   scenarios in §15. Acceptance: the feature file passes under `make test`.
7. **Documentation and probe.** Update the documents in §16, run the
   operator probe, and replace each "to be confirmed" here with what was
   observed.
8. **Follow-up, decided separately.** Deprecate `resolve --message` (§13).

Decision gate: the lifecycle login source and the pool file mode, which gated
step 3, are settled in §18. Step 7's probe must complete before the users'
guide describes the command as supported.

[^1]: The `pr-babysitting` skill as installed on the operator's host on 12
    December 2026: the sections "Manual-comment identity contract" and
    "Lifecycle identity contract" of `SKILL.md`, "Posting helper" in
    `references/comments.md`, and the reference implementation
    `scripts/post-manual-comment.sh`. The `comenq-coderabbit` skill defers to
    the same contract for manual comments.

[^2]: VK at the inspected revision:
    [`src/main.rs`](https://github.com/leynos/vk/blob/101744e6d1146933c913cac2c4f8311f814cc4ac/src/main.rs),
    [`src/cli_args.rs`](https://github.com/leynos/vk/blob/101744e6d1146933c913cac2c4f8311f814cc4ac/src/cli_args.rs),
    [`src/commands.rs`](https://github.com/leynos/vk/blob/101744e6d1146933c913cac2c4f8311f814cc4ac/src/commands.rs),
    [`src/ref_parser/`](https://github.com/leynos/vk/tree/101744e6d1146933c913cac2c4f8311f814cc4ac/src/ref_parser),
    [`src/resolve/rest.rs`](https://github.com/leynos/vk/blob/101744e6d1146933c913cac2c4f8311f814cc4ac/src/resolve/rest.rs),
    and
    [`Cargo.toml`](https://github.com/leynos/vk/blob/101744e6d1146933c913cac2c4f8311f814cc4ac/Cargo.toml).

[^3]: GitHub Docs,
    [REST API endpoints for pull request review comments](https://docs.github.com/en/rest/pulls/comments),
    consulted 12 December 2026.

[^4]: The watch design, `docs/vk-watch-design.md`, and
    `docs/adrs/adr-0003-watch-app-authentication.md`, both on `main` at commit
    `a26a206`.

[^5]: GitHub Docs,
    [REST API endpoints for issue comments](https://docs.github.com/en/rest/issues/comments),
    consulted 12 December 2026.

[^6]: [RFC 9562: Universally Unique Identifiers (UUIDs)](https://www.rfc-editor.org/rfc/rfc9562).

[^7]: The `pr-babysitting` skill, `references/awaiting-coderabbit.md`,
    "Bounded issue-comment observation" and "Inline response observation", as
    installed on 12 December 2026.

[^8]: GitHub Docs,
    [Rate limits for the REST API](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api),
    consulted 12 December 2026.

[^9]: [ADR 001: GitHub API client](adrs/adr-0001-github-api-client-modernisation.md).
