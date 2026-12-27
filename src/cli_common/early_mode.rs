//! Decide the output mode before ordinary argument parsing.
//!
//! A usage error must be machine-framed when `--json` was requested, yet the
//! error occurs before `clap` has produced any parsed value. This module
//! walks the raw argument vector with the real command grammar: it skips
//! option values, stops at `--`, and recognizes `--json` only as an option of
//! the `watch` or `reply` sub-command. A substring scan would mistake another option's
//! value, or a literal argument after `--`, for the flag.

use std::ffi::OsString;

use clap::{Arg, Command};

/// Name of the sub-command whose framing this module decides.
const WATCH_COMMAND: &str = "watch";
/// Long name of the machine-output flag.
const JSON_FLAG: &str = "json";

/// What the raw argument vector says about output framing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct EarlyMode {
    /// Whether the selected sub-command is `watch`.
    pub(crate) is_watch: bool,
    /// Whether the selected sub-command is `reply`.
    pub(crate) is_reply: bool,
    /// Whether the selected command was asked for machine output.
    pub(crate) wants_json: bool,
}

impl EarlyMode {
    /// These commands guarantee a diagnostic document on grammar errors.
    const fn supports_json(self) -> bool {
        self.is_watch || self.is_reply
    }
}

/// Inspect `argv` (including the program name) against the `root` grammar.
///
/// # Examples
///
/// ```ignore
/// let mode = detect(&Cli::command(), &["vk".into(), "watch".into(), "--json".into()]);
/// assert!(mode.is_watch && mode.wants_json);
/// ```
pub(crate) fn detect(root: &Command, argv: &[OsString]) -> EarlyMode {
    let mut mode = EarlyMode::default();
    let mut selected: Option<&Command> = None;
    let mut tokens = argv.iter().skip(1).peekable();
    while let Some(token) = tokens.next() {
        // A token that is not Unicode cannot spell an option name, so it is a
        // positional argument.
        let Some(text) = token.to_str() else { continue };
        if text == "--" {
            break;
        }
        if read_token(root, &mut selected, &mut mode, text) {
            // As `clap` does, leave a token that spells an option where it
            // is: the option before it is missing its value.
            tokens.next_if(|next| !spells_an_option(next));
        }
    }
    mode
}

/// Whether `token` would be read as an option, not as a value.
fn spells_an_option(token: &OsString) -> bool {
    token
        .to_str()
        .is_some_and(|text| !matches!(classify(text), Token::Positional))
}

/// Fold one argument into `mode` and `selected`.
///
/// Returns whether the argument consumes the token after it as its value.
fn read_token<'a>(
    root: &'a Command,
    selected: &mut Option<&'a Command>,
    mode: &mut EarlyMode,
    text: &str,
) -> bool {
    let scope = Scope {
        root,
        selected: *selected,
    };
    match classify(text) {
        Token::Long {
            name,
            has_inline_value: false,
        } if mode.supports_json() && name == JSON_FLAG => {
            mode.wants_json = true;
            false
        }
        Token::Long {
            name,
            has_inline_value,
        } => !has_inline_value && scope.long_takes_value(name),
        Token::Shorts(cluster) => scope.short_cluster_takes_next(cluster),
        Token::Positional if selected.is_none() => {
            *selected = root.find_subcommand(text);
            mode.is_reply = selected.is_some_and(|command| command.get_name() == "reply");
            mode.is_watch = selected.is_some_and(|command| command.get_name() == WATCH_COMMAND);
            false
        }
        Token::Positional => false,
    }
}

/// The shape of one raw argument.
enum Token<'a> {
    /// `--name` or `--name=value`.
    Long {
        /// Option name without the leading dashes or any inline value.
        name: &'a str,
        /// Whether the value is attached with `=`.
        has_inline_value: bool,
    },
    /// `-abc`: a cluster of short options, without the leading dash.
    Shorts(&'a str),
    /// Anything else, including a lone `-`.
    Positional,
}

/// Classify `text`, which is neither `--` nor non-Unicode.
fn classify(text: &str) -> Token<'_> {
    if let Some(long) = text.strip_prefix("--") {
        let (name, has_inline_value) = long
            .split_once('=')
            .map_or((long, false), |(name, _)| (name, true));
        return Token::Long {
            name,
            has_inline_value,
        };
    }
    text.strip_prefix('-')
        .filter(|rest| !rest.is_empty())
        .map_or(Token::Positional, Token::Shorts)
}

/// Commands whose options are valid at the current position.
struct Scope<'a> {
    /// Top-level command, whose options remain visible for global arguments.
    root: &'a Command,
    /// Selected sub-command, once one has been seen.
    selected: Option<&'a Command>,
}

impl Scope<'_> {
    /// Find an option visible at this position.
    fn find(&self, matches: impl Fn(&Arg) -> bool) -> Option<&Arg> {
        self.selected
            .into_iter()
            .chain(std::iter::once(self.root))
            .flat_map(Command::get_arguments)
            .find(|arg| matches(arg))
    }

    /// Return true when the long option `name` consumes the next token.
    fn long_takes_value(&self, name: &str) -> bool {
        self.find(|arg| arg.get_long() == Some(name))
            .is_some_and(|arg| arg.get_action().takes_values())
    }

    /// Return true when a short-option cluster consumes the next token.
    ///
    /// The first value-taking option ends the cluster: it takes the rest of
    /// the cluster as its value, or the next token when nothing follows it.
    fn short_cluster_takes_next(&self, cluster: &str) -> bool {
        let mut letters = cluster.chars();
        while let Some(letter) = letters.next() {
            let takes_value = self
                .find(|arg| arg.get_short() == Some(letter))
                .is_some_and(|arg| arg.get_action().takes_values());
            if takes_value {
                return letters.next().is_none();
            }
        }
        false
    }
}

#[cfg(test)]
#[path = "early_mode_tests.rs"]
mod tests;
