# vk Design

This document describes the design and functionality of the `vk` command line
application from user experience and architecture perspectives.

## Overview

`vk` (View Komments) is a CLI tool for inspecting unresolved GitHub pull
request comments. Users supply a pull request URL or number, and `vk` fetches
the associated review threads through the GitHub GraphQL API. Each thread is
printed with syntax highlighting using Termimad. Diffs appear once per thread,
even when multiple comments reference the same code.

## User Experience

The experimental [reply command](vk-reply-design.md) answers one existing
comment without resolving its thread.
[ADR 004](adrs/adr-0004-reply-token-pool-identity.md), amended by
[ADR 0006](adrs/adr-0006-reply-token-file-pools.md), sets its dedicated posting
identity and explicit token-pool selection.

- **Simple invocation**: `vk pr <url-or-number>` prints unresolved comments with
  colourful formatting.

- **Targeted review**: append file paths after the pull request to show only
  comments for those files.

- **Focused thread**: include a `#discussion_r<ID>` fragment in the pull
  request reference to view a single thread starting from that comment.

- **Fragment semantics**: when a `#discussion_r<ID>` fragment is supplied,
  file filters are ignored and both resolved and unresolved threads are
  searched. If the discussion lacks comments, the tool prints an explicit
  message.

- **Permalink format**: GitHub review comment links always end with a
  `#discussion_r<ID>` fragment as documented in GitHub's guide to linking to
  pull request comments.[^github-link]

- **Concise output**: Each thread shows the diff once followed by all comments,
  reducing clutter when multiple remarks target the same line.

- **Outdated threads**: hidden by default; pass `-o` (`--show-outdated`) to
  include them when needed.

- **Error visibility**: A broken pipe ends output successfully. Other write or
  flush failures stop the command with an I/O diagnostic and exit status 1.

- **Banners**: Output opens with a `code review` banner
  (`========== code review ==========`) and ends with an `end of code review`
  banner (`========== end of code review ==========`). A `review comments`
  banner (`========== review comments ==========`) separates reviewer summaries
  from the printed threads.

- **Resolve threads**: `vk resolve <comment-ref>` resolves the thread via the
  `resolveReviewThread` GraphQL mutation. When compiled with the
  `unstable-rest-resolve` feature and a reply message is supplied (`-m`), it
  posts a reply via the REST API before resolving. The REST reply is served
  through [octocrab](https://docs.rs/octocrab) (see
  [ADR 001](adrs/adr-0001-github-api-client-modernisation.md)), pinning
  `x-github-api-version: 2022-11-28`; status handling stays in `vk` via
  octocrab's raw request route. If the REST reply fails the command aborts
  without calling `resolveReviewThread`, does not retry, and does not apply
  backoff; missing comments return a warning and continue. The resolver pages
  through the pull request's `reviewThreads` connection using typed
  `graphql_client` operations (see `src/resolve/graphql.rs`), scanning each
  thread's first 100 comments for the requested `fullDatabaseId` and extracting
  the owning thread identifier. The earlier design paged a flat
  `reviewComments` connection, a field that does not exist in GitHub's
  published schema and only ever worked against mocked responses; codegen
  validation exposed the latent bug. An accepted limitation follows: a comment
  beyond the first 100 comments of a single thread is not found. Pagination
  detects repeated or non-advancing cursors and aborts with an error rather
  than looping indefinitely. This subcommand requires `GITHUB_TOKEN` with
  sufficient scopes. A REST reply needs only `Pull requests` repository
  permission set to write on a fine-grained token. Separately, resolving the
  GraphQL thread requires an actor GitHub permits to resolve that thread
  (`viewerCanResolve`); a classic token needs the appropriate repository scope.
  If no token is supplied, the command aborts rather than performing anonymous
  calls. Resolution steps emit debug spans via `tracing` to aid diagnostics;
  the binary initializes `tracing_subscriber::fmt()` with an environment
  filter, so running with `RUST_LOG=vk=debug` (or a more specific filter)
  surfaces the spans on stderr. The command handler constructs its GraphQL
  client through the shared builder before any REST reply, so `--transcript`
  records its thread lookup and resolve mutation; the REST reply itself is not
  recorded. Each transcript entry contains the request payload and up to 500
  characters of the response body, with a trailing `...` appended when
  truncated; a transport failure, including a response-body read failure after
  headers arrive, produces no entry for that attempt. A transcript that cannot
  be opened emits a `WARN` event, visible when `RUST_LOG` enables warnings, and
  resolution continues without recording.

- **Configurable timeouts**: `--http-timeout` and `--connect-timeout`
  override the default 10 s request and 5 s connection limits for REST replies.

<!-- mdformat off -->

\[^github-link\]: GitHub Docs. "Linking to a pull request comment."

<!-- markdownlint-disable-next-line MD013 -->

<https://docs.github.com/en/articles/linking-to-a-pull-request-comment>

<!-- mdformat on -->

## Architecture

The modernization of `vk`'s GitHub API access — octocrab for the REST resolve
path, hyper transport for the bespoke GraphQL client, and `graphql_client`
codegen for typed queries — is governed by
[ADR 001](adrs/adr-0001-github-api-client-modernisation.md).

The code centres on these printing helpers:

<!-- mdformat off -->

1. `write_comment_body` formats a single comment body to any `Write`
   implementation, prefixing the author banner with the speech-balloon icon from
   `vk::icons`.
2. `write_thread` iterates over a thread and emits each comment as a
   `---`-framed block. Each block opens with a blank line, then a
   `🌍 <permalink>` line, then a `📄 <path>:` heading and the formatted diff
   hunk (rendered only for the first comment of the thread, so the diff is
   shown once), then a blank line, then the `💬 <author> wrote:` banner and the
   rendered comment body. A single blank line precedes the closing `---`, which
   doubles as the opening break for the next comment in the thread.
3. `write_review` writes a single review banner using the memo icon from
   `vk::icons` and shares the body-rendering pipeline with `write_comment_body`.

The emoji glyphs above are defined once in [`src/icons.rs`](../src/icons.rs) as
`ICON_PERMALINK`, `ICON_FILE`, `ICON_COMMENT`, and `ICON_REVIEW`, and
re-exported via `vk::icons` so the renderer, its unit tests, and the CLI
integration tests share a single source of truth.

<!-- mdformat on -->

`run_pr` fetches review threads, then the latest review from each reviewer when
a selected thread remains. When an unfragmented listing has no thread after
selection, it reports the empty state and returns before reading reviews, so
those reviews go unshown. The private `Empty::for_files` projection is used
only by this review selection step to distinguish an empty listing from an
empty file filter; renderers receive the resulting state without reproducing
that policy. A `#discussion_r<ID>` fragment instead selects the thread owning
that comment from resolved and unresolved threads. A missing comment returns
`CommentNotFound`, even when the pull request has no threads. A matching
outdated thread hidden by the default visibility rule reports that it is
outdated and names `--show-outdated`. A visible fragment can reach the reviews
even when no unresolved thread exists. When reviews are read, the listing is
taken to exhaustion, following `pageInfo` through every page, before the latest
review per author is selected, so a review GitHub returns on a later page is
never missed. That selection is per author; it is not the pull request's
aggregate `reviewDecision`, which `vk` does not request. The helper
`fetch_review_threads_with_options` accepts a `FetchOptions` struct. For an
unfragmented listing, it skips outdated threads before comment pagination unless
`--show-outdated` is set, avoiding unnecessary requests. A fragment includes
outdated threads in the search so the comment can be found. If the initial page
already identifies a hidden outdated match, it reports the outdated result
without loading that thread's remaining comments. Otherwise it applies the
visibility rule after the search. Ordinary listings select by resolution,
outdated state and file before loading comment continuations. An explicit
discussion search first checks every initial comment page for a known owner. If
none contains the target, it loads candidate continuations until it finds the
comment. A hidden outdated match stops on the page where it appears; a visible
discussion loads every remaining page. A known match does not depend on
unrelated continuations. The selected domain thread holds plain comments
without pagination metadata. Its `CommentLoadState` marks a hidden outdated
match as potentially partial; visible discussions are complete. The command
projection rechecks file selection for callers that supply in-memory threads.
After fetching the data, `write_pr` emits the `code review` banner, summary and
reviews. It emits the `review comments` banner only when there are threads to
render with `write_thread`. The final banner reads `end of code review`. Each
writer stops at the first error. Both `pr` and `issue` flush before returning
success. The shared `finish_output` boundary treats a broken pipe as successful
termination and propagates other write and flush failures as `VkError::Io`.
Review threads missing the GraphQL `isOutdated` field are treated as current
(client-side default) to preserve legacy fixture compatibility.

### Watching CI and describing commands

`vk watch` is a separate observer with its own authentication, state machine,
and output contract; [VK watch design](vk-watch-design.md) describes it and
[ADR 003](adrs/adr-0003-watch-app-authentication.md) records why it
authenticates as a GitHub App. It shares the configuration loader and the
argument module with the other commands and nothing else. `vk context` writes a
machine-readable description of every command, assembled in
[src/agent_context.rs](../src/agent_context.rs) from the parser's own grammar.

### CLI arguments

Runtime flags and subcommand options live in
[src/cli_args.rs](../src/cli_args.rs). Keeping these structures in a dedicated
module isolates the lint expectations generated by `clap` and keeps `main.rs`
focused on orchestrating API calls and printing results. The public
`GlobalArgs`, `PrArgs`, and `IssueArgs` structures are fully documented so
their purpose and merge semantics are clear to downstream users. `PrArgs`
accepts an optional list of file paths that limits output to matching comments.
When the reference includes a `#discussion_r<ID>` fragment, the command fetches
all threads, including resolved ones, and selects the one containing the
specified comment, trimming the thread so printing begins with that entry.

The `vk-graphql` workspace crate owns typed GraphQL execution. Networking
composition resides in [src/api/mod.rs](../src/api/mod.rs). The command
assembly validates credentials before opening an optional transcript, then
passes the prepared sink and bounded attempt metrics recorder to
`GraphQLClient::from_parts`. Internal callers can select a different attempt
recorder through `ClientRecording` while assembling a client from validated
inputs. Construction performs no file I/O. The client's `run_operation` method
accepts a `graphql_client::GraphQLQuery` operation and its generated variables;
named operation documents under `graphql/` are checked against the vendored
schema at compile time. Internal consumers use `run_operation_as` and
`paginate_operation_as` when a hand-written response target or cursor
pagination is needed. Paginated operations implement `CursorVariables`, and
traversal stops at 1,000 pages or on the first error, discarding accumulated
items when an error occurs.

The GraphQL client owns its request, response, and pagination error types.
`GraphQlError` distinguishes construction, transport, timeout, body limit, HTTP
status, rate limits, HTTP 5xx retry hints, envelope decoding, GraphQL errors,
missing data, data decoding, and cursor failures. Malformed envelopes receive an
`EnvelopeKind` at the decoder boundary, so retry classification does not
inspect response text. A GraphQL problem retains GitHub's optional type, path,
and extensions alongside its message. A completed non-success HTTP response
retains its status and any structured GraphQL problems in `HttpGraphQlDetails`,
including when an HTTP 5xx response supplies `Retry-After`. When GitHub sends
both data and errors, the client returns the structured errors and records that
partial data was discarded; its displayed diagnostic omits the raw body excerpt
from diagnostics and retry traces, even when the problem list is malformed.
Data presence is checked independently of problem decoding. HTTP failure
excerpts are limited to plain text without JSON or HTML delimiters and complete
GraphQL response objects without data. A prefix, including an HTML wrapper,
cannot turn a malformed envelope into a printable excerpt. The retry policy
matches typed cases. The command layer alone converts `GraphQlError` to
`VkError` in `src/graphql_error_adapter.rs`; `src/error.rs` owns the command
error type.

`PageInfo` and `CursorHistory` live together under
`crates/vk-graphql/src/pagination.rs`. The former validates a page's next
cursor; the latter rejects repeated cursors. `PaginationError` distinguishes a
missing cursor, a repeated cursor, and the 1,000-page bound. `traverse_pages`
owns those invariants for collecting operations and early-exit branch or thread
lookups; the visitor can stop before the next cursor is checked. Feature wire
adapters treat nullable repository, pull request, and issue nodes as
`MissingResource` values before mapping their response into domain data. These
resource fields require a wire key: explicit `null` means a missing resource,
while an omitted key is malformed response data. Review-thread and comment node
lists must also be complete before an explicit discussion can be reported
missing. A null list or entry makes the search inconclusive and exits 1. A
comment node without `fullDatabaseId` is also inconclusive. A complete empty
list can establish absence and exits 3 for an explicit target. The resolver
applies the same rule across all fetched pages; it never sends a mutation after
an inconclusive lookup.

Requests are sent through a one-attempt transport port
([crates/vk-graphql/src/port.rs](../crates/vk-graphql/src/port.rs)); the
direct Hyper adapter
([crates/vk-graphql/src/transport.rs](../crates/vk-graphql/src/transport.rs))
uses rustls with Mozilla's webpki roots; this replaces the former `reqwest`
client. The total-request timeout spans both sending the request and collecting
the response body. Unlike the previous client, this transport supports neither
system proxies (`HTTP(S)_PROXY`) nor HTTP redirects, neither of which the
GraphQL path uses. These transport choices are governed by ADR 001.

`crates/vk-graphql/src/github_rate_limit.rs` owns GitHub's shared rate-limit
interpretation for GraphQL, `vk watch`, and `vk reply`. It accepts a status,
headers, bounded body, and observation time. It has no transport or credential
dependency. Adapters may call it after a response arrives, then apply their own
policy. GraphQL uses a bounded server-directed retry or reports the delay,
watch updates its allowance and stream pause, and reply stops after a refused
write. A 403 without a rate-limit signal remains a permission refusal.
`Retry-After` accepts seconds and HTTP dates, with the reset time as a fallback
only for primary limits. A primary message also identifies the allowance when
the remaining header is absent. Watch uses one deadline for the response head
and bounded body. Its HTTP collector keeps definitive rate-limit headers when
the body fails. Reply can refine a 429 with an otherwise ambiguous reset before
the write deadline expires. ADR 0008 records the shared interpretation and
amends ADR 001's historical retry-preservation constraint for explicit rate
limits.

## Utility

Splitting the printing logic into reusable `write_*` functions enables testing
without capturing stdout. The behavioural test `write_thread_emits_diff_once`
verifies that diffs appear only once per thread.

Comment bodies can include raw HTML. The helper `collapse_details` uses
`html5ever` to parse each comment and collapse root `<details>` blocks to their
`<summary>` text. Nested blocks are discarded to keep the output concise.

## Sequence Diagram

```mermaid
sequenceDiagram
    participant Main
    participant MadSkin
    participant ReviewThread
    participant ReviewComment

    Main->>ReviewThread: for each thread
    Main->>MadSkin: write_thread(&skin, &thread)
    MadSkin->>ReviewComment: get first comment
    MadSkin->>Main: emit 🌍 url, 📄 path, diff hunk
    MadSkin->>ReviewComment: write_comment_body(skin, first)
    MadSkin->>Main: emit `---` closing break
    MadSkin->>ReviewComment: for remaining comments
    MadSkin->>Main: emit 🌍 url
    MadSkin->>ReviewComment: write_comment_body(skin, c)
    MadSkin->>Main: emit `---` closing break
```

## Class Diagram

The diagram below outlines the relationships between review threads, comments,
and related page information as modelled in the GraphQL schema.

```mermaid
classDiagram
    class ReviewThread {
        +ID! id
        +Boolean! isResolved
        +Boolean isOutdated
        +CommentConnection! comments
    }
    class CommentConnection {
        +[ReviewComment!]! nodes
        +PageInfo! pageInfo
    }
    class ReviewComment {
        +String! body
        +String! diffHunk
        +Int originalPosition
        +Int position
        +String! path
        +String! url
        +User author
    }
    class PageInfo {
        +Boolean! hasNextPage
        +String endCursor
    }
    class User {
        +String! login
    }
    ReviewThread "1" --> "1" CommentConnection : comments
    CommentConnection "1" --> "0..*" ReviewComment : nodes
    ReviewComment "0..*" --> "0..1" User : author
    CommentConnection "1" --> "1" PageInfo : pageInfo

    class ReviewThreadsService {
        +fetchReviewThreads(client: GraphQLClient, repo: String, number: Int): [ReviewThread!]!
    }
```

The GraphQL executor is an unpublished `vk-graphql` workspace crate. It owns
the bounded transport, response classification, retry, and cursor traversal.
Command modules own credentials, transcripts, domain projection, and printing.
The separate `vk-test-support` development crate owns reusable process
fixtures. ADR 0011 records these package boundaries.

## GraphQL Error Handling

Only a parsed, named GraphQL query may retry. `graphql-parser`, already used
transitively by query code generation, is a direct runtime dependency for this
decision. A mutation, subscription, malformed document or unmatched operation
is sent once so an ambiguous write cannot be replayed. ADR 0009 records the
policy and amends ADR 001 and ADR 0008; ADR 0010 refines prompt authentication
failure and server-directed waits for other HTTP 5xx refusals.

The internal `request_loop::next_delay` helper owns the pure delay and
wait-budget decision for this GraphQL query loop. The loop alone records
retries and sleeps; other adapters retain their own retry rules.

Watch uses the clock held by its budget for absolute response dates. Only the
API adapter calls `Budget::observed_at` to settle HTTP and refused stream
responses. Subscription creation obtains that time through
`ApiClient::observed_at`. The stream listener supplies its injected session
clock when an attempted connection returns a refusal. Both paths pass the
observation to `refusal` for absolute retry dates. Refusal checks without a
delay use `github_rate_limit::limit_kind` to avoid reading a clock. The shared
classifier adds timing information only when a consumer supplies an observation
time.

Issue, review, resolution, and watch operations use
`api::scalars::graphql_number` to enforce the signed GraphQL Int range before
widening the variable for code generation. Watch also validates the pull
request number during target parsing, before acquiring credentials. Run IDs
remain independent of the GraphQL range. Only HTTP 200 can supply a snapshot.
The shared decoder preserves type-only GitHub problems with an empty diagnostic
so watch can still classify access refusals and rate limits. Watch retains
server error headers for settlement even when the body exceeds the limit. All
bounded HTTP pools disable automatic replay of cancelled requests. Only the
owning operation can decide whether another attempt is permitted.

The HTTP transport receives a wall-time function for absolute reset headers.
Both completed and interrupted bodies use this source. Request deadlines, retry
sleeps and elapsed measurements use the Tokio runtime clock, so a paused test
runtime controls monotonic time without coupling the GraphQL client to the
watch session. The request loop alone uses `wait_for_retry` to charge scheduler
overshoot on directed waits. The pure budget calculation receives durations and
never reads a clock.

Typed transport causes distinguish request construction, connection, timeout,
body limit and body-read failures. A query retries connection, timeout and
body-read failures, HTTP 5xx, and a response lacking data. A request that
cannot be built, including an unsupported endpoint URI, fails before sending.
An oversized body or an ordinary HTTP 4xx is permanent. Completed HTTP failures
retain their numeric status. HTTP 401 reports from headers without waiting for
the body, as ADR 0010 requires. Other ordinary 4xx responses, except HTTP 429,
use at most 250 ms of the remaining request deadline to retain completed body
details without delaying stalled failures. An advertised oversized early 4xx
names both the status and the body limit. For HTTP 403, that window can
identify a body-only limit. If its body takes longer, the failure names the
incomplete classification and elapsed classification window, rather than
claiming a confirmed permission denial or the full request timeout. Rate-limit
evidence already present in headers remains typed. This bound favours prompt
permission failures over late body-only limit diagnostics; it never permits a
guessed retry. HTML-looking malformed successful responses retain the
historical transient treatment. When an explicitly identified GitHub rate limit
has a usable delay within the remaining `request_timeout` wait budget, the
query may retry. `Retry-After` applies to any limit, while only a primary limit
uses the reset timestamp. Otherwise the client reports the primary, secondary
or unspecified limit and any known delay. A failed body read preserves
rate-limit evidence from the status and headers. An incomplete ordinary 4xx
body retains the permanent HTTP status and any authentication diagnostic. An
oversized body remains a size-limit failure even with rate-limit headers. HTTP
5xx with `Retry-After` retains its status and server-directed wait, using the
same wait budget without being called a rate limit; a 5xx without a usable hint
follows ordinary backoff. Unknown chunked 401 body sizes are not measured,
because authentication is reported from the headers.

`RetryConfig` controls the number of retries, the base exponential delay,
jitter and the timeout of each HTTP attempt. By default, a query can retry five
times with a 200 ms base delay and full jitter from `backon`; accumulated
server-directed rate waits may total at most 30 seconds. Empty responses
include the HTTP status, operation name and a bounded body snippet. Error
contexts carry a redacted request snippet, replacing sensitive fields such as
`token` with `<redacted>`. Paginated operations discard partial results when a
later request or mapping fails, preserving all-or-nothing semantics.

The diagram below illustrates how deserialization errors surface the JSON path
and a response snippet, helping developers quickly locate schema mismatches.

```mermaid
sequenceDiagram
    participant Client as GraphQLClient
    participant Server as GraphQL API
    participant Serde as serde_path_to_error
    participant Adapter as Command error adapter
    participant Caller as Command
    Client->>Server: Send GraphQL query
    Server-->>Client: Return JSON response
    Client->>Serde: Attempt to deserialize response
    alt Deserialization fails
        Serde-->>Client: Return error with path
        Client-->>Client: Format error with path and snippet
        Client-->>Adapter: Return GraphQlError::UndecodableData
        Adapter-->>Caller: Return VkError::BadResponseSerde
    else Deserialization succeeds
        Serde-->>Client: Return deserialized object
        Client-->>Caller: Return object
    end
```

## PR Reference Resolution

For an explicit discussion, the PR command uses `review::select` to first
locate the comment with `thread_for_comment` across all thread states. Only
this focused view can distinguish a missing comment (exit 3) from an outdated
match hidden until `--show-outdated` is passed. Ordinary listings retain their
early filtering before comment pagination.

When `vk pr` is invoked, it determines the target pull request through a
flexible resolution process. The following diagram illustrates the three
supported input modes and their resolution paths.

```mermaid
flowchart TD
    START[vk pr invoked] --> CHECK_REF{Reference<br/>provided?}

    CHECK_REF -->|No| AUTO[Auto-detect from branch]
    CHECK_REF -->|Yes| PARSE_REF{Parse reference}

    PARSE_REF -->|"#discussion_r..."| FRAG_ONLY[Fragment-only reference]
    PARSE_REF -->|"owner/repo#N or URL"| FULL_REF[Full reference]
    PARSE_REF -->|"N"| NUMBER_ONLY[Number only]

    AUTO --> SET_NO_FRAG[fragment = None]
    FRAG_ONLY --> SET_FRAG[fragment = input]

    subgraph branch_detect [Branch-based PR Detection]
        GET_BRANCH[Get current branch<br/>via git symbolic-ref]
        GET_BRANCH --> BRANCH_OK{Symbolic ref<br/>resolved?}
        BRANCH_OK -->|No| ERR_DETACHED[Error: detached HEAD]
        BRANCH_OK -->|Yes| GET_REPO[Get repo: --repo →<br/>FETCH_HEAD → origin]
        GET_REPO --> REPO_OK{Repo<br/>found?}
        REPO_OK -->|No| ERR_REPO[Error: repo not found]
        REPO_OK -->|Yes| QUERY_PR[Query GitHub for PR<br/>matching branch]
        QUERY_PR --> PR_FOUND{PR<br/>found?}
        PR_FOUND -->|No| ERR_NO_PR[Error: no PR for branch]
    end

    SET_NO_FRAG --> GET_BRANCH
    SET_FRAG --> GET_BRANCH

    PR_FOUND -->|"Yes, fragment present"| FETCH_WITH_FRAG
    PR_FOUND -->|"Yes, no fragment"| FETCH_THREADS

    FULL_REF --> EXTRACT[Extract owner, repo,<br/>number, fragment]
    EXTRACT --> HAS_FRAG{Has<br/>fragment?}
    HAS_FRAG -->|Yes| FETCH_WITH_FRAG
    HAS_FRAG -->|No| FETCH_THREADS

    NUMBER_ONLY --> NEED_REPO[Resolve repo: --repo<br/>→ FETCH_HEAD → origin]
    NEED_REPO --> FETCH_THREADS

    FETCH_THREADS[Fetch review threads] --> DISPLAY[Display comments]
    FETCH_WITH_FRAG[Threads by<br/>fragment]
    FIND_THREAD[Find thread<br/>with comment]
    FETCH_WITH_FRAG --> FIND_THREAD
    FIND_THREAD --> DISPLAY
```

The sequence diagram below shows the module interactions during branch-based PR
auto-detection, illustrating how the CLI, parser, and API modules collaborate
to resolve the PR context.

```mermaid
sequenceDiagram
    participant User as User/CLI
    participant Cmd as commands.rs
    participant Branch as commands/branch.rs
    participant RefParse as ref_parser.rs
    participant BranchPR as branch_pr.rs
    participant Git as Git Repo
    participant API as GitHub GraphQL API

    User->>Cmd: vk pr (no reference arg)
    Cmd->>Branch: resolve_branch_and_repo(default_repo, None)
    Branch->>RefParse: current_branch_impl(dir)
    RefParse->>Git: symbolic-ref HEAD
    Git-->>RefParse: branch name
    Branch->>RefParse: repo_from_fetch_head_impl(dir), repo_from_origin_impl(dir)
    RefParse->>Git: FETCH_HEAD, origin URL
    Git-->>RefParse: repo context
    RefParse-->>Branch: branch and repository
    Branch-->>Cmd: BranchContext (repo, branch, head owner)
    Cmd->>BranchPR: fetch_pr_for_branch(client, repo, branch)
    BranchPR->>API: GraphQL PR_FOR_BRANCH_QUERY
    API-->>BranchPR: PR nodes
    BranchPR-->>Cmd: PR number
    Cmd->>API: Fetch PR details, reviews
    API-->>Cmd: PR data
    Cmd-->>User: Output PR information
```

### Repository resolution order

Both `resolve_branch_and_repo` (in `commands/branch.rs`) and `parse_reference`
(in `ref_parser/parse.rs`) consult the same three sources, in this priority
order, when they have to map a bare PR or issue number to a GitHub repository:

1. **`--repo` flag or `VK_REPO`** — the configured default, parsed via
   `parse_repo_str`. Highest precedence because the user has stated it
   explicitly.
2. **`.git/FETCH_HEAD`** — populated by `git fetch`. In fork workflows it
   continues to point at the upstream repository where pull requests live, so
   it must beat `origin`.
3. **`origin` remote URL** — the last-resort fallback. This lets `vk pr`
   succeed in a fresh `git worktree add` target where `git fetch` has not yet
   been run inside the worktree, so `FETCH_HEAD` does not yet exist.

`resolve_branch_and_repo` calls `repo_from_origin_impl` lazily. On the happy
path, when `--repo` resolves the repository, it spawns `git` twice: once for
`symbolic-ref` and once for the head-owner lookup. When `FETCH_HEAD` resolves
the repository, it spawns `git` three times, adding `rev-parse`. The head-owner
lookup disambiguates same-name branches across forks.

### Test fixtures for Git-aware code

The `commands` and `ref_parser` test suites exercise the resolution order
through `GitRepoFixture` in `crates/vk-test-support/src/git_fixture.rs`. It
builds a hermetic temporary Git repository via `git init` and
`git symbolic-ref`, with optional `with_origin` and `with_fetch_head` builders.
All constructors return `io::Result<Self>` so a broken test environment
surfaces a clear error instead of a panic.

The fixture never changes the process working directory. The resolution code
takes the directory to run `git` in
(`resolve_branch_and_repo(default_repo, dir)` and the `*_impl` helpers in
`ref_parser/git.rs`); production passes `None` for the process working
directory and tests pass the fixture's path.

## Configuration and features

`vk` reads configuration files using `ortho_config` v0.12.0, which layers
values from files, environment variables and CLI arguments. TOML is always
available because `ortho_config`'s default features enable it; JSON5 and YAML
formats are enabled through the `json5` and `yaml` features on `ortho_config`,
which pull in the required parsers as transitive dependencies. The `Cargo.toml`
forwards for `toml`, `json5`, and `yaml` are kept so callers can select formats
explicitly. The REST API base URL defaults to `https://api.github.com` but can
be overridden with `GITHUB_API_URL` for testing. The command adapter loads that
override only for a non-empty resolve reply. The lazy reply operation captures
the endpoint and passes it to `RestClient::new`. Both that adapter and the
GraphQL client use `Endpoint` to require HTTPS or numeric loopback HTTP. Watch
retains its narrower origin policy. Dispatch receives the parsed CLI together
with the argument list and the environment supplied at startup.

Explicit configuration selectors fail closed. A non-empty `--config-path` or
`VK_CONFIG_PATH` value must name a readable file in an enabled format, even
when automatic discovery would also find a candidate; a missing, unreadable,
malformed, or disabled-format selector produces a configuration error. An unset
or empty `VK_CONFIG_PATH` selects nothing and leaves automatic discovery in
charge. An empty `--config-path=` is rejected because the option requires a
non-empty path; the release guide draws the same distinction between an empty
environment selector and an empty required path.

A selector covers the whole configuration document. The global loader applies
it to root settings, and `config_loader::subcommand` composes the selected file
chain's `[cmds.<name>]` layers with the environment and CLI layers for the
chosen subcommand. The selected file replaces automatic file discovery, so a
`[cmds.<name>]` value in an automatic candidate cannot override or break the
selection; environment and CLI values still sit above it. Without a selector,
the upstream subcommand loader keeps automatic discovery unchanged. Arguments
after `--` are literals and are never treated as selectors.

The application loader in `config_loader.rs` preserves the generated
`--config-path` argument, filters the empty CLI flatten group, and prepends the
global defaults. The outer `Cli` exposes the hidden, global `--config-path`
option so the selector reaches that loader from the binary and is accepted
after the subcommand as well as before it. It does not pre-validate the
selected file because v0.12.0 marks every non-empty selector as a required
discovery candidate; parse and selection failures are propagated as
`VkError::Config` so the user sees a `configuration error: …` message instead
of a silent fallback.

### Review selection and rendering

The command handler resolves the repository and number once and binds them to
two read operations. The review use case requests the required thread
visibility, then uses pure `review::select` to apply file and discussion
selection. It loads reviews only for selected threads and uses pure
`review::project` to produce the grouped report with file counts, latest
reviews and selected threads. An empty selection retains one of three reasons.
The private `Empty::for_files` helper classifies empty file projections without
involving the renderer. Rendering takes the report and a writer. Other crate
front ends can reuse the selection and projection without parsing terminal
output. Library export is tracked separately by issue #498.

This result represents the existing grouped review. ADR 0007's proposed
timeline can project its own chronological events from the underlying reads. It
must not reconstruct discarded review history from the latest reviews.

### Outbound GitHub requests

Each REST writer owns its own Hyper pool. The shared `bounded_http` builder
configures the connection deadline and disables automatic cancelled-request
replay. Credentials and destinations remain local to the individual adapters.
For optional resolve replies, use Octocrab's service builder and its base URI,
authentication and header layers. Its default builder appends the requested
user agent after its own and leaves the wrong identity first on the wire. The
explicit layers send one release identifier and the pinned API version without
changing the raw response or the operation deadline.

### Resolve sequencing

The resolve handler keeps option validation private to this command, validates
endpoints and constructs the GraphQL client. It binds lookup and mutation
operations to that client, then supplies them with a lazy optional reply future
to `resolve_comment`. The reply future constructs its REST client only after a
successful lookup. `resolve::workflow` polls lookup, reply and resolution in
that order and preserves partial-write guidance after an acknowledged reply.
The resolve use case owns the command and GraphQL stage spans; the reply future
owns its stage span. Neither use case reads process configuration or constructs
an adapter.

### Command failure classification

The grouped review, issue reader and resolver share the exit mapping in
`main::exit_code`. Follow table 3 in the
[PR agent design](vk-pr-agent-design.md#failures-and-compatibility) for usage,
configuration, delivery, and missing targets. Exit 4 remains reserved for a
future stale-cursor contract. An incomplete search cannot prove absence and
remains an operational failure. A rejected token is a provider failure unless
the command detected missing credentials before the request.

The reference parser owns local reference and Git errors. Preserve typed
configuration sources and GraphQL failures through the command boundary.
Context construction and serialization retain separate causes. Dispatch matches
every command once. Load personal credentials only in the branches that need
them. Watch and reply retain their separately documented outcomes.
