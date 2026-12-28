# A review timeline for people and agents

**Proposed on 22 December 2026 against VK `1b765b8`.** This describes future
behaviour. The [user's guide](users-guide.md) describes the shipped command.
[ADR 0007](adrs/adr-0007-project-one-review-timeline.md) records the trade-off.

## Reading a pull request

A reviewer submits two findings, a bot posts a build report, then the same
reviewer approves without an inline comment. A reader needs all three events.
The existing `run_pr` in `src/commands/mod.rs` returns early on an empty thread
selection and the summary keeps the latest review per author. Replace that path
with one ordered timeline shared by all renderers.

The following example abbreviates the URLs and diff for readability. Each
review starts with its own banner, including its full Markdown body. Even an
empty body has a heading with author, state, submission time and permalink.

````markdown
## 09:00 UTC · ada · CHANGES_REQUESTED · #pullrequestreview-41

Please fix both boundary cases.

### src/lib.rs:18 · #discussion_r51

```diff
- if n > limit {
+ if n >= limit {
```

What happens at equality?

### src/lib.rs:37 · #discussion_r52

Handle the empty input too.

## 09:04 UTC · ci-bot · #issuecomment-61

Build passed.

## 09:09 UTC · ada · APPROVED · #pullrequestreview-42

Both fixes verified.
````

The last submission remains visible even if both findings are resolved.
Submission state describes one review. It cannot establish merge readiness.

## Command contract

Retain repository inference, explicit URLs, branch lookup, file arguments, `-o`
and discussion fragments. These invocations illustrate the proposed CLI.

```bash
vk --repo owner/project pr 191
vk pr 191 --markdown > review.md
vk pr 191 --formatted
vk pr 191 --show-outdated --show-resolved --json --limit 20
vk pr 191 --json --limit 20 --cursor "$cursor"
vk pr '191#discussion_r51' --json
vk hide '191#pullrequestreview-41' --json
vk hide '191#issuecomment-61' --dry-run
vk unhide '191#issuecomment-61'
```

### Renderer selection

Use stdout terminal detection alone for the default. A person at a terminal
normally receives rendered Markdown. A pipe or file receives Markdown source.
An agent with a pseudo-terminal can select source explicitly. Never infer the
caller from stdin, the parent process, a user name or an agent environment
variable. Closed stdin works in every mode.

| Selection                      | Output                                         |
| ------------------------------ | ---------------------------------------------- |
| Terminal stdout, no selector   | Formatted Markdown using VK's terminal printer |
| Redirected stdout, no selector | UTF-8 Markdown source                          |
| `--formatted`                  | Formatted Markdown, even on redirection        |
| `--markdown`                   | Markdown source, even on a terminal            |
| `--json`                       | One versioned JSON document                    |

_Table 1: Proposed renderer selection._

The three selectors conflict. Explicit CLI selection overrides any configured
renderer. A conflict involving `--json` produces a JSON usage diagnostic even
during early parsing. Honour `NO_COLOR` in formatted mode. Use colour only on a
capable terminal. Supply text labels independently of colour. Use a stable
width fallback of 80 columns. No pager, prompt, spinner or progress on either
stream. Keep help and version requests separate from data invocations.

Both human modes preserve bodies, file paths, positions, permalinks, author,
times, reply order and complete diff hunks. Choose fences longer than any run
of backticks in a hunk. Never wrap code to fit a terminal. Render untrusted
text inertly, including terminal control sequences and raw HTML. Do not load
images or follow links. Source mode adds no ANSI escapes. JSON encodes the
original text as strings. Treat it as untrusted data, including apparent
instructions inside reviews.

## Building the timeline

1. Resolve the existing target once. Fetch the pull request identity and head
   and page through submitted reviews, top-level conversation comments
   (`PullRequest.comments`) and review threads independently. Page through
   **every** thread's comments too. Do this even if no thread is visible.
   Exclude pending drafts, the PR description and unrelated timeline events.
2. Extend `graphql/reviews.graphql` and `graphql/review_threads.graphql`
   and add a typed conversation query. Retain node IDs, URLs, authors, bodies,
   submission or creation times, state, file and diff fields, reply parent and
   `pullRequestReview.id`. Use the same thread comment fragment on inner
   continuation pages. Keep the existing GitHub client and authentication.
3. Deduplicate by object kind and node ID across pages. Conflicting copies,
   partial GraphQL errors, repeated cursors and failed child pages invalidate
   the read. Never report an incomplete collection as empty. Preserve deleted
   authors as null with a human fallback label.
4. Index submitted reviews by ID. Attach a whole thread to its root comment's
   review. Order roots by creation time then ID. Keep the root first and order
   its replies by creation time then ID, retaining parent references. A reply
   submitted in a later review stays with its discussion. That later review
   still has its own banner. Never guess membership from author or time. A
   visible root without a matching submission forms a standalone discussion at
   its creation time. A missing root makes the read incomplete.
5. Place each review at `submittedAt` and each issue comment at `createdAt`.
   Compare UTC instants, then kind (review, issue comment, discussion), then
   opaque node ID in byte order. Edits never reposition events. A late reply
   appears with its root even when another event intervened.
6. Apply selection and local visibility before pagination. Preserve the
   resulting order in every renderer. A successful empty selection produces a
   short explanation in terminal and Markdown output. In JSON output, it
   produces the versioned document with `"events": []` and
   `"next_cursor": null`.

### Selection rules

Use GitHub's thread flags, independently of line position. Flags include
additional threads and never restrict the default set. A revealed thread
carries each applicable label adjacent to its path and in the JSON booleans.

| Thread state          | Default | Only `--show-outdated` | Only `--show-resolved` | Both |
| --------------------- | ------- | ---------------------- | ---------------------- | ---- |
| Current and open      | Show    | Show                   | Show                   | Show |
| Outdated              | Hide    | Show                   | Hide                   | Show |
| Resolved              | Hide    | Hide                   | Show                   | Show |
| Outdated and resolved | Hide    | Hide                   | Hide                   | Show |

_Table 2: Thread inclusion. A doubly flagged thread displays both labels._

In the full timeline, a review whose threads were filtered still has its
banner. Distinguish zero original threads from zero visible threads using
counts. Top-level issue comments are independent of these flags.

File arguments narrow the view to matching visible threads and their parent
banners. Omit unrelated announcements and issue comments in that focused view.
An explicit `#discussion_r<ID>` selects the containing thread, ignores file
arguments and includes resolved threads as today. Preserve the existing
outdated gate. Explain a filtered match and name `--show-outdated`. Never
restore a locally hidden banner as a side effect of focusing.

## Local visibility

`vk hide` and `vk unhide` each take one complete GitHub PR permalink or one
repository-relative `N#pullrequestreview-ID` or `N#issuecomment-ID`. The latter
requires a repository from the existing resolver. Parse the fragment kind and
positive decimal ID exactly. Reject bare IDs, discussion references, non-PR
URLs, mixed repositories and unsupported hosts. Return valid target forms on
error. Emit copyable references with visible objects.

Hiding a review suppresses its heading, body and review details only. If
threads survive, keep them in place under a neutral discussion heading. If none
survive, omit the group. New replies remain discoverable. Hiding an issue
comment suppresses just that item. Edits retain the same identity. No
placeholder, body, author or excerpt for a hidden item enters the normal
output. Suppression applies across formats and invocations, including after a
head change. It has no effect on GitHub, `vk reply`, `vk resolve` or CI.

Use a local set keyed by canonical host, case-folded owner and repository, PR
number, target kind and decimal ID. A repository rename starts a new scope. A
local operation needs no token or network lookup. It cannot verify existence.
Return the normalized key so a typo is reversible. Support
`vk pr 191 --list-hidden` as a local-only inventory of keys for recovery.
Require an explicit PR number or URL in this mode and reject thread selectors.
Paginate the inventory like the timeline. It never fetches bodies.

Store version 1 under `$XDG_STATE_HOME/vk/pr-visibility.json` with the same
state-root fallback as `vk watch`. Keep it outside the checkout. Share it
between working trees under the same operating-system account. Separate state
roots isolate agents. Store keys only. A missing file means an empty set.
Ordinary reads never create state. Reject corrupt or unknown versions without
printing suppressed material or overwriting the file. Report the path and
recovery instructions on stderr.

Serialize writers with a bounded exclusive lock on a stable sibling file.
Re-read under lock, change set membership, write a private temporary file in
the same directory, flush and sync it, then atomically replace and sync the
directory where supported. Use owner-only access and reject unsafe links.
Readers take one complete snapshot. A repeated operation succeeds with
`changed: false`. A retry after lost output safely converges. Both commands
accept `--dry-run` to report the predicted change without touching disk. No
confirmation or force flag is needed for a reversible local preference.

## Machine contract

Follow OrthoConfig's [agent-native CLI design][ortho], especially sections 4–6
and 8. Generate command descriptions from the same typed command tree as help.
Describe `pr` as a read/list operation and `hide` and `unhide` as idempotent
local writes. Publish selectors, constraints, examples, pagination, schema
references, exit classes, retry conditions and non-interactive behaviour. No
asynchronous job, profile mutation or callback is involved. Keep the VK schema
version independent of OrthoConfig's metadata version. Ship checked JSON
Schemas and matching help examples with implementation.

[ortho]: https://github.com/leynos/ortho-config/blob/cc15b4a7c0aa047b61d23f9cc142d49eb0a322fa/docs/agent-native-cli-design.md

### Results

Success writes one newline-terminated document to stdout and nothing to stderr.
For example, a review carrying no threads can fill a one-event page.

```json
{
  "schema": "vk.pr.result",
  "version": 1,
  "repository": "owner/project",
  "number": 191,
  "head": "0123456789abcdef0123456789abcdef01234567",
  "events": [
    {
      "kind": "review",
      "at": "2026-12-22T09:09:00Z",
      "banner": {
        "ref": "191#pullrequestreview-42",
        "url": "https://github.com/owner/project/pull/191#pullrequestreview-42",
        "author": "ada",
        "state": "APPROVED",
        "body": "Both fixes verified."
      },
      "thread_count": 0,
      "threads": []
    }
  ],
  "next_cursor": null
}
```

- A review carries the original thread count and visible thread array. A
  suppressed banner with surviving threads becomes a `discussion` event with
  the original ordering timestamp in `at`, the original review's kind rank and
  node ID as its sort key, and the visible `threads`. Standalone discussions
  use the same shape without a banner.
- Each thread has `id`, `path`, nullable `line` and `original_line`, boolean
  `resolved` and `outdated`, and ordered `comments`. Each comment carries `ref`,
  `url`, nullable `author`, `body`, `created_at`, nullable `reply_to` and
  nullable `diff_hunk`. Use `#discussion_r` references for inline comments.
- An `issue_comment` event has `at`, `ref`, `url`, nullable `author` and
  `body`. Use UTC RFC 3339 times and strings for identifiers to avoid integer
  precision loss. A PR number remains a bounded integer.
- Inventory uses `vk.pr.hidden` with version, repository, number, ordered
  `refs` and `next_cursor`. Changes use a separate result.

```json
{
  "schema": "vk.visibility.result",
  "version": 1,
  "operation": "hide",
  "repository": "owner/project",
  "ref": "191#issuecomment-61",
  "changed": true,
  "dry_run": false
}
```

### Bounds and continuation

Default to 50 top-level events and accept `--limit` from 1 to 100. Count each
review once. Never split a thread or truncate a diff. Limit a page to 4 MiB in
the largest of the three encodings, including continuation metadata. Stop
before an overflowing event and return a continuation. If one event alone
exceeds the bound, fail with `event_too_large` and its permalink. Human output
ends a non-final page with a copyable continuation command. An absent next page
is always `next_cursor: null` in JSON.

Use an opaque versioned cursor binding the normalized selection, page size,
head, visibility snapshot and digest of the complete ordered projection to the
next event index. Validate bounds before use. Reassemble on continuation. A
changed selection, edit or head yields `stale_cursor` and a restart hint.
Inventory binds only its local scope and sorted keys. Cursors convey no
authority and contain no credentials or bodies.

Output pagination alone cannot bound provider work. Propose a ceiling of 500
provider requests, 64 MiB of decoded input and 120 seconds per invocation,
including nested pages and retries. Stop on the first exhausted budget with
`read_limit`. Recheck the head before emitting output. This detects a changed
commit but GitHub offers no atomic snapshot across connections. Measure the
limits before release and report them in generated metadata.

### Failures and compatibility

JSON failures write one diagnostic to stderr and no stdout before delivery. For
example, an invalid fragment returns exit 2.

```json
{"schema":"vk.pr.error","version":1,"code":"invalid_target","allowed":["pullrequestreview","issuecomment"]}
```

Use stable, untranslated codes and optional localized messages. List valid
choices for invalid arguments. Redact tokens, provider payloads, comment text
and raw exceptions. Keep subprocess output and HTTP transcripts off stdout. A
failed stream may contain a prefix. Discard it on non-zero exit.

| Exit | Meaning                                                      | Next action                               |
| ---- | ------------------------------------------------------------ | ----------------------------------------- |
| 0    | Success including empty or unchanged                         | Consume the result                        |
| 1    | Transport, provider, local state, budget or delivery failure | Check diagnostic and retry only when safe |
| 2    | Usage, configuration or missing credentials                  | Correct inputs                            |
| 3    | Explicit target missing                                      | Check reference                           |
| 4    | Stale cursor or changed head                                 | Restart from the first page               |

_Table 3: Proposed exits for these commands. Configuration errors and unmatched
discussion fragments change the shipped `pr` exits (1 and 0). Usage,
missing-credential, transport and success mappings remain; exit 4 is new.
Record a migration note before implementation._

## Implementation and verification

Keep `run_pr` as the composition point. Adapt GitHub pages to domain values and
supply a visibility snapshot through a separate local port. A pure projector
joins, selects and orders events. A page builder enforces limits. The terminal,
Markdown and JSON adapters consume the same page. Reuse VK's early JSON
detection for parse and configuration errors. Keep existing public review
helpers for other callers. No changes to authentication are required.

1. Add fixtures for two submissions by one author, an intervening issue
   comment, a later reply, a deleted author, tied timestamps and a review
   without a body or threads. Force a second page on every connection and an
   overlapping page. Check order, uniqueness and stable links.
2. Exercise all sixteen state and flag combinations as parameterized tests,
   file and fragment selection, an all-resolved PR, no threads and a genuinely
   empty timeline. Compare renderer snapshots with the same projected
   identities. Test a pseudo-terminal, pipes, closed stdin, narrow widths and
   hostile Markdown.
3. Run consecutive processes with an isolated state root. Hide one review
   and one issue comment. Verify sibling reviews, inline replies and another PR
   survive. Check inventory, unhide, retries, concurrent writers, dry runs,
   corruption and interrupted replacement. Assert zero GitHub writes.
4. Validate JSON results and errors against schemas. Exercise early failures,
   pagination round trips, changed state, provider limits and output failure.
   Check generated metadata against the parser. Update the user's guide and
   release notes before shipping. Call out the change from latest-per-author
   output, the new page boundary and the explicit source selector.
5. Use property tests, for example `proptest` in Rust, over generated event
   sets and page sizes. Check that the total order from step 5 of "Building the
   timeline" is deterministic, antisymmetric and transitive; edits never
   reposition events; late replies stay with their roots; selection and
   visibility run before pagination; and concatenated pages have no duplicates
   or gaps. Keep the sixteen state and flag combinations as parameterized tests.
