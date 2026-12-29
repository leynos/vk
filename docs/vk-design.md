# vk Design

This document describes the design and functionality of the `vk` command line
application from user experience and architecture perspectives.

[ADR 0010](adrs/adr-0010-validated-github-identifiers.md) defines the
validation and ownership boundaries for GitHub identifiers. The pure `RepoSlug`
value is constructed before Git discovery or GitHub requests and shared by
reference parsing, watch, and reply. `ResourceNumber` owns the GraphQL `Int`
range check; distinct comment and thread IDs prevent those values from being
passed as pull request numbers. Command and reply adapters retain the typed
values until the HTTP boundary. Pull request number validation precedes App key
loading. The watch GraphQL adapter decodes head, base and rollup commit SHAs as
`CommitSha` on every page. Malformed identifiers fail as protocol errors. Case
differences normalize before comparisons. Adapters convert types to wire values
only when making a request or presenting output.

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

- **Error visibility**: Failures encountered while printing a thread are logged
  to stderr instead of being silently discarded.

- **Banners**: Output opens with a `code review` banner
  (`========== code review ==========`) and ends with an `end of code review`
  banner (`========== end of code review ==========`). A `review comments`
  banner (`========== review comments ==========`) separates reviewer summaries
  from the printed threads.

- **Resolve threads**: `vk resolve <comment-ref>` resolves the thread via the
  `resolveReviewThread` GraphQL mutation. When compiled with the
  `unstable-rest-resolve` feature and a reply message is supplied (`-m`), it
  posts a reply via the REST API before resolving. `resolve::ReplyOptions`
  groups the optional body and request budgets at this feature's sole call
  site; other commands do not use it. The REST reply is served through
  [octocrab](https://docs.rs/octocrab) (see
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
  than looping indefinitely. On a host with `watch-host.toml` it authenticates
  as the GitHub App unless an explicit `--github-token` selects the personal
  path; under the App, `--message` is refused before any request (ADR 0012).
  Otherwise it requires `GITHUB_TOKEN` with sufficient scopes. A REST reply
  needs only `Pull requests` repository permission set to write on a
  fine-grained token. Separately, resolving the GraphQL thread requires an
  actor GitHub permits to resolve that thread (`viewerCanResolve`); a classic
  token needs the appropriate repository scope. If no credential is supplied,
  the command aborts rather than performing anonymous calls. Resolution steps
  emit debug spans via `tracing` to aid diagnostics; the binary initializes
  `tracing_subscriber::fmt()` with an environment filter, so running with
  `RUST_LOG=vk=debug` (or a more specific filter) surfaces the spans on stderr.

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

`run_pr` fetches the latest review from each reviewer and all unresolved
threads. When no thread remains after the applicable selection it reports the
empty state and returns before reading reviews, so those reviews go unshown.
The selection is the file filters, or, when a `#discussion_r<ID>` fragment is
present, the single thread owning that comment; because the fragment path also
asks for resolved threads, it can select one and reach the reviews even when no
unresolved thread exists. When reviews are read, the listing is taken to
exhaustion, following `pageInfo` through every page, before the latest review
per author is selected, so a review GitHub returns on a later page is never
missed. That selection is per author; it is not the pull request's aggregate
`reviewDecision`, which `vk` does not request. The helper
`fetch_review_threads_with_options` accepts a `FetchOptions` struct and skips
outdated threads before comment pagination unless `--show-outdated` is set,
avoiding unnecessary requests. After printing a `code review` banner and a
summary, the reviews are printed, followed by a `review comments` banner and
the individual threads. If standard output is closed (broken pipe), the run
terminates early. The comments banner is only emitted when threads will be
printed; otherwise it is omitted. Other errors from `print_thread` and banner
printing are surfaced via logging. Once all threads have been printed, a final
banner reading `end of code review` confirms completion. Review threads missing
the GraphQL `isOutdated` field are treated as current (client-side default) to
preserve legacy fixture compatibility.

### Watching CI and describing commands

`vk watch` is a separate observer with its own state machine and output
contract; [VK watch design](vk-watch-design.md) describes it and
[ADR 003](adrs/adr-0003-watch-app-authentication.md) records why it
authenticates as a GitHub App. `vk pr`, `vk issue`, and `vk resolve` share the
App sign-in, `watch-host.toml` loader, and request ledger under
[src/github_app/](../src/github_app/); [ADR 0012](adrs/adr-0012-shared-app-authentication-for-commands.md)
records that boundary and the per-command permissions. The App GraphQL adapter
keeps response text out of diagnostics and transcripts, retries transient read
failures within a fixed bound, classifies rate-limited 403 replies as rate
limits, and sends mutations once with an uncertain outcome reported when the
response is lost, ambiguous, or lacks the expected payload. Commands without
App configuration keep the personal-token path. `vk context` writes a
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

Networking logic resides in [src/api/mod.rs](../src/api/mod.rs). It exports
`GraphQLClient`, `Endpoint`, `Token`, and `RetryConfig`. `GraphQLClient::new`,
`with_endpoint`, and `with_endpoint_retry` construct clients with the standard
or an explicit endpoint and retry settings. Its public `run_operation` method
accepts a `graphql_client::GraphQLQuery` operation and its generated variables;
named operation documents under `graphql/` are checked against the vendored
schema at compile time. Internal consumers use the `run_operation_as` and
`paginate_operation_as` boundaries when a hand-written response target or
cursor pagination is needed. Paginated operations implement `CursorVariables`,
and traversal stops at 1,000 pages or on the first error, discarding
accumulated items when an error occurs.

Requests are sent by a private hyper-based transport
([src/api/client/transport.rs](../src/api/client/transport.rs)) that uses
rustls with Mozilla's webpki roots; this replaces the former `reqwest` client.
The total-request timeout spans both sending the request and collecting the
response body. Unlike the previous client, this transport supports neither
system proxies (`HTTP(S)_PROXY`) nor HTTP redirects, neither of which the
GraphQL path uses. These transport choices are governed by ADR 001.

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

## GraphQL Error Handling

GraphQL requests are retried when a network error occurs or the response lacks
data. Retry behaviour is configurable through `RetryConfig`, covering the
number of attempts, the base delay for the exponential backoff, and whether to
apply jitter. By default, the client tries an operation up to five times,
waiting `200ms * 2^attempt` with full jitter supplied by `backon` so concurrent
callers spread out as delays grow. Empty responses include the HTTP status, the
operation name, and a short response-body snippet to aid triage. Error contexts
also carry a redacted snippet of the request payload, replacing sensitive
fields such as `token` with `<redacted>`. Paginated operations discard partial
results when a later request or mapping fails, preserving all-or-nothing
semantics.

The diagram below illustrates how deserialization errors surface the JSON path
and a response snippet, helping developers quickly locate schema mismatches.

```mermaid
sequenceDiagram
    participant Client as GraphQLClient
    participant Server as GraphQL API
    participant Serde as serde_path_to_error
    Client->>Server: Send GraphQL query
    Server-->>Client: Return JSON response
    Client->>Serde: Attempt to deserialize response
    alt Deserialization fails
        Serde-->>Client: Return error with path
        Client-->>Client: Format error with path and snippet
        Client-->>Caller: Return VkError::BadResponseSerde
    else Deserialization succeeds
        Serde-->>Client: Return deserialized object
        Client-->>Caller: Return object
    end
```

## PR Reference Resolution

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
        BRANCH_OK -->|No| ERR_DETACHED[Report missing repository, detached HEAD or Git failure]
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
    Branch->>RefParse: current_branch(dir)
    RefParse->>Git: bounded symbolic-ref HEAD
    Git-->>RefParse: branch name or error
    Branch->>RefParse: resolve_repository(explicit, discover)
    RefParse->>Git: bounded FETCH_HEAD, then origin
    Git-->>RefParse: repo context or error
    RefParse-->>Branch: repository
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

The command boundary validates the selected default once for `pr`, `issue`, and
`resolve`, even when the reference is a full URL. Dispatch passes the parsed
`DefaultRepo` to these three adapters in a borrowed `RepositoryCommand`. It
keeps the CLI token separate from the merged settings so identity selection
retains the source of the credential. Only dispatch constructs these inputs.

The configuration loader's `repository_layer` preserves a non-string file value
as an explicitly invalid empty repository until the highest priority source is
selected. Its normalization also covers a profile layer if one is supplied,
although `GlobalArgs` does not currently enable named profiles. This keeps a
valid override effective and lets the command report a repository usage error
for a selected non-string value.

`parse_reference` in `ref_parser/parse.rs` classifies an explicit URL or bare
number without I/O. For a bare number it returns an optional repository. The
command validates any required discussion fragment before consulting Git. The
issue, pull request, resolve and branch command paths supply
`resolve_repository` with a one-shot asynchronous lookup. Only an absent
repository invokes the lookup. The `discover_repository` adapter owns the Git
queries and propagates failures. The shared Git runner returns `GitOutput` only
for successful values and known absence diagnostics. The branch adapter maps an
absent checkout to `RepoNotFound` and a detached HEAD to an absent branch.
Spawn and read failures remain `GitDiscovery` errors. This preserves the
following priority order:

1. **`--repo` flag or `VK_REPO`** — the configured default, parsed via
   `parse_repo_str`. Highest precedence because the user has stated it
   explicitly. A value that fails validation produces a usage error naming the
   setting, before any Git lookup or API request.
2. **`.git/FETCH_HEAD`** — populated by `git fetch`. Only GitHub remote URLs
   count; a local fetch path such as `upstream/repo.git` does not. In fork
   workflows a GitHub fetch continues to point at the upstream repository where
   pull requests live, so it must beat `origin`.
3. **`origin` remote URL** — the last-resort fallback, also restricted to
   GitHub remotes. This lets `vk pr` succeed in a fresh `git worktree add`
   target where `git fetch` has not yet been run inside the worktree, so
   `FETCH_HEAD` does not yet exist.

`git_discovery::remote_repository` owns this Git-detected-remote check. Its
`fetch_remote` helper removes the object, merge marker and recognized named ref
description from a fetch record. Bare quoted refs must begin with `refs/`, and
all names must have safe segments and a single `' of` separator. It keeps the
whole remote field so a local directory containing spaces cannot supply a
GitHub-looking suffix. `FETCH_HEAD` does not encode whether a description is a
ref or a local path: a path can copy even a canonical description exactly. The
parser therefore treats these forms as a discovery heuristic, discards
ambiguous records and leaves explicit `--repo` as the reliable choice for an
untrusted checkout. The repository parser checks the URL authority before
accepting an optional HTTPS username and owner/name path. Call
`remote_repository` only for `FETCH_HEAD` and `origin`; explicit `--repo` input
continues through the repository parser at the command boundary.

`resolve_branch_and_repo` calls `repo_from_origin` lazily. On the happy path,
when `--repo` resolves the repository, it spawns `git` twice: once for
`symbolic-ref` and once for the head-owner lookup. When `FETCH_HEAD` resolves
the repository, it spawns `git` three times, adding `rev-parse`. The head-owner
lookup disambiguates same-name branches across forks. `git_discovery.rs` owns
the sole production Git launcher. It bounds each pipe, applies a deadline,
kills a cancelled child, and bounds the regular `FETCH_HEAD` file read. Git
spawn, read, and output failures propagate separately from absent remotes.

### Test fixtures for Git-aware code

The `commands` and `ref_parser` test suites exercise the resolution order
through `GitRepoFixture` in `src/test_utils/`. It builds a hermetic temporary
Git repository via `git init` and `git symbolic-ref`, with optional
`with_origin` and `with_fetch_head` builders. All constructors return
`io::Result<Self>` so a broken test environment surfaces a clear error instead
of a panic.

The fixture never changes the process working directory. The resolution code
takes the directory to run `git` in
(`resolve_branch_and_repo(default_repo, dir)` and the adapters in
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
be overridden with `GITHUB_API_URL` for testing.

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

### Identifier propagation

Internal fetchers carry `ResourceNumber` to variable construction. The public
primitive wrappers retain their validation contract. Review-thread wire IDs are
validated before entering the public compatibility representation, then carried
as `ThreadId` into comment pagination. Watch base identities use
`Option<CommitSha>` so workflow-run absence is explicit until output rendering.
