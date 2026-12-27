//! Arguments for the `watch` sub-command.
//!
//! `watch` observes continuous-integration evidence for one pull request
//! revision. The struct carries the agent-facing behaviour, renderer, and
//! output declarations beside the `clap` grammar so that generated command
//! context and the parser cannot drift apart.

use clap::{Parser, ValueEnum};
use ortho_config::OrthoConfig;
use serde::{Deserialize, Serialize};

/// How `watch` learns that the observed state may have changed.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TransportPolicy {
    /// Prefer an event stream and fall back to admitted polling.
    Auto,
    /// Require an event stream.
    Sse,
    /// Poll without subscribing to events.
    Poll,
}

/// When `watch` colours its human output.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorPolicy {
    /// Colour only when stdout is a terminal.
    Auto,
    /// Always colour.
    Always,
    /// Never colour.
    Never,
}

/// Parameters accepted by the `watch` sub-command.
#[derive(Parser, Deserialize, Serialize, Debug, OrthoConfig, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is an independent command-line switch fixed by the watch contract \
              (docs/vk-watch-design.md §3); folding them into enums would change the grammar"
)]
#[command(name = "watch")]
#[ortho_config(
    prefix = "VK",
    behaviour(interaction = "non_interactive", mutation = "read_only"),
    renderer(
        human(
            supported = true,
            tty = "adapts",
            closed_stdin = "ignored",
            colour = "auto",
            progress = "never",
            pager = "never",
            plain = "available",
            stdout = "text",
            stderr = "text"
        ),
        machine(
            supported = true,
            tty = "independent",
            closed_stdin = "ignored",
            colour = "never",
            progress = "never",
            pager = "never",
            width = "unbounded",
            plain = "always",
            stdout = "structured",
            stderr = "structured",
            subprocess_inheritance = "forbidden"
        )
    ),
    output(
        supports_json = true,
        stdout = "data",
        stderr_diagnostics = true,
        exit_class(
            name = "satisfied",
            meaning = "Complete evidence satisfies the selected CI policy"
        ),
        exit_class(
            name = "checks_failed",
            meaning = "Complete observation has a negative CI verdict"
        ),
        exit_class(name = "usage", meaning = "Invalid target, options, or configuration"),
        exit_class(
            name = "authentication",
            meaning = "Credentials or required resource access unavailable"
        ),
        exit_class(name = "superseded", meaning = "The pinned head changed"),
        exit_class(
            name = "observation_unavailable",
            meaning = "Unsupported capability, incomplete policy, or unclassifiable evidence"
        ),
        exit_class(name = "timeout", meaning = "The overall deadline expired"),
        exit_class(name = "interrupted", meaning = "The caller cancelled observation")
    )
)]
pub struct WatchArgs {
    /// Canonical GitHub pull request URL to observe.
    #[arg(required = true, value_name = "PR-URL")]
    #[serde(skip_deserializing)]
    pub target: String,
    /// Evaluate the complete applicable required-check set.
    #[arg(long)]
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "crate::bool_predicates::not"
    )]
    pub required: bool,
    /// Require this exact full head commit at startup and final verification.
    #[arg(long, value_name = "FULL-SHA")]
    #[serde(skip_deserializing)]
    pub expect_head: Option<String>,
    /// Start again on each new head instead of stopping when it moves.
    #[arg(long, conflicts_with = "expect_head")]
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "crate::bool_predicates::not"
    )]
    pub follow_head: bool,
    /// How state changes are discovered (default: auto).
    #[arg(long, value_enum, value_name = "POLICY")]
    pub transport: Option<TransportPolicy>,
    /// Overall deadline such as `45m` or `2h` (default: 45m, maximum: 24h).
    #[arg(long, value_name = "DURATION")]
    pub timeout: Option<String>,
    /// Emit one JSON result on stdout, or one JSON diagnostic on stderr.
    #[arg(long)]
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "crate::bool_predicates::not"
    )]
    pub json: bool,
    /// With `--json`, write progress records as JSON Lines before the result.
    #[arg(long, requires = "json")]
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "crate::bool_predicates::not"
    )]
    pub stream: bool,
    /// Never prompt. Watch is always non-interactive; the flag is accepted.
    #[arg(long)]
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "crate::bool_predicates::not"
    )]
    pub no_input: bool,
    /// Display at most this many check records (default: 50, maximum: 200).
    #[arg(long, value_name = "N")]
    pub limit: Option<u32>,
    /// Render human output without symbols or colour.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "crate::bool_predicates::not")]
    pub plain: bool,
    /// When to colour human output (default: auto).
    #[arg(long, value_enum, value_name = "WHEN")]
    pub color: Option<ColorPolicy>,
}
