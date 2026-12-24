//! The experimental reply grammar and its agent-facing write contract.

use clap::Parser;
use ortho_config::OrthoConfig;
use serde::{Deserialize, Serialize};

/// Answer exactly one GitHub comment. Only preferences participate in merging.
#[derive(Parser, Deserialize, Serialize, Debug, OrthoConfig, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent clap switches mirror the public reply grammar, as for WatchArgs"
)]
#[command(name = "reply")]
#[ortho_config(
    prefix = "VK",
    behaviour(interaction = "non_interactive", mutation = "write"),
    renderer(
        human(
            supported = true,
            tty = "independent",
            closed_stdin = "eof",
            colour = "never",
            progress = "never",
            pager = "never",
            plain = "always",
            stdout = "text",
            stderr = "text"
        ),
        machine(
            supported = true,
            tty = "independent",
            closed_stdin = "eof",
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
        exit_class(name = "posted", meaning = "Verified, matched or previewed a reply"),
        exit_class(name = "failed", meaning = "Write rejected or unclassified failure"),
        exit_class(
            name = "usage",
            meaning = "Invalid reference, body, options or configuration"
        ),
        exit_class(name = "authentication", meaning = "Identity unavailable or refused"),
        exit_class(
            name = "target_unavailable",
            meaning = "Comment missing, mismatched or unusable"
        ),
        exit_class(
            name = "outcome_unverified",
            meaning = "Check the discussion before retrying"
        ),
        exit_class(name = "rate_limited", meaning = "GitHub rate limit reached"),
        exit_class(
            name = "upstream_unavailable",
            meaning = "GitHub unavailable before posting"
        ),
        exit_class(name = "timeout", meaning = "Overall deadline expired"),
        exit_class(name = "interrupted", meaning = "Cancelled before posting")
    )
)]
pub struct ReplyArgs {
    /// GitHub comment URL or `[NUMBER]#discussion_rID` or `[NUMBER]#issuecomment-ID`.
    #[arg(value_name = "COMMENT-REFERENCE")]
    #[serde(skip)]
    pub reference: String,
    /// Literal reply body.
    #[arg(
        short = 'm',
        long,
        conflicts_with = "body_file",
        required_unless_present = "body_file"
    )]
    #[serde(skip)]
    pub message: Option<String>,
    /// Read the body from PATH, or from stdin for a single dash.
    #[arg(short = 'F', long, value_name = "PATH")]
    #[serde(skip)]
    pub body_file: Option<std::path::PathBuf>,
    /// Repository for a short reference.
    #[arg(long, value_name = "OWNER/REPO")]
    #[serde(skip)]
    pub repo: Option<String>,
    /// Reuse a UUID and check for a previous reply before posting.
    #[arg(long, value_name = "UUID")]
    #[serde(skip)]
    pub tracking_id: Option<String>,
    /// Explicitly mention the inline comment author.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "crate::bool_predicates::not")]
    pub mention: bool,
    /// Request a visible tracking ID in the response.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "crate::bool_predicates::not")]
    pub track: bool,
    /// Preview the composed message after checking the target.
    #[arg(long)]
    #[serde(skip)]
    pub dry_run: bool,
    /// Select a host token-pool entry by its final filename.
    #[arg(long, value_name = "NAME")]
    #[serde(skip)]
    pub posting_credential: Option<String>,
    /// Overall deadline (default 60s, maximum 10m).
    #[arg(long, value_name = "DURATION")]
    pub timeout: Option<String>,
    /// Emit one JSON result or diagnostic.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "crate::bool_predicates::not")]
    pub json: bool,
    /// Never prompt, including when this option is absent.
    #[arg(long)]
    #[serde(skip)]
    pub no_input: bool,
}
