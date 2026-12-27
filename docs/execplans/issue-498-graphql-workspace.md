# Extract the GraphQL executor and share command types

## Purpose and acceptance

[Issue #498](https://github.com/leynos/vk/issues/498) completes the package
boundary in [#492](https://github.com/leynos/vk/issues/492). A consumer outside
the application must run one typed query and traverse multiple pages without
importing command policy. The CLI must use the same argument types as its
library tests. Shared fixture code belongs in a development dependency.

## Decisions and prerequisites

[ADR 0001](../adrs/adr-0001-github-api-client-modernisation.md) keeps query
documents with the application. [ADR 0011][boundary] records package ownership
and versioning. The executor depends on the error types from #493, the
transport and decoder from #494 and the traversal from #495. Feature adapters
from #496 and watch admission from #497 remain application code.

## Implementation and verification

1. Import arguments and HTML rendering from the library. Remove binary
   re-exports and repeated source declarations. Move cross-target HTTP, Git and
   process fixtures into `vk-test-support`. Run the argument and subcommand
   cases together in `cargo test --test cli_args_merge`.
2. Move the executor, bounded transport and traversal to `vk-graphql`. Keep
   authorization headers and transcripts in the client adapter. Watch must
   admit each attempt, preserve deferrals and perform no automatic retries.
   Keep the GitHub schema in the application. Each derive resolves paths from
   the manifest of its own package.
3. Build and run the independent consumer with the commands below. It checks
   the greeting, cursor progression and two results in order. The normal
   dependency graph must exclude `vk`, `vk-test-support`, `clap` and
   `ortho_config`. The workflow checks this boundary before coverage.
4. Run the workspace gates. Check the binary, library and test dependency
   files emitted by Rust for overlapping source paths. Treat any lost quota or
   retry assertion, duplicated module, leaked command dependency or missing
   example as a failure. Revert the extraction as a unit if the package split
   cannot preserve these contracts.

```sh
cargo build --locked --package vk-graphql --lib
cargo tree --locked --package vk-graphql --edges normal --prefix none
cargo run --locked --package vk-graphql --example consumer
cargo test --locked --workspace --doc --all-features
make check-fmt
make lint
make test
make markdownlint
make nixie
```

## Outcome

The executor and test support have independent manifests. The consumer uses its
own small schema and a local scripted transport. The GitHub operations still
compile inside the features that own them. Registry publication and changes to
public command behaviour remain outside this work.

[boundary]: ../adrs/adr-0011-separate-command-and-graphql-crates.md
