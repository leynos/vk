//! Parse the `--timeout` duration and enforce its bounds.
//!
//! The accepted grammar is one or more `<integer><unit>` terms with the units
//! `ms`, `s`, `m`, and `h`, for example `45m`, `2h`, or `1h30m`. The deadline
//! must be positive and no longer than 24 hours.

use std::time::Duration;
use thiserror::Error;

/// Watch deadline applied when neither the command line nor configuration sets one.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_mins(45);
/// Longest deadline accepted by the first release.
pub(crate) const MAX_TIMEOUT: Duration = Duration::from_hours(24);

/// Why a duration was rejected.
#[derive(Debug, Error, PartialEq, Eq, Clone, Copy)]
pub(crate) enum DurationError {
    /// The text does not follow the `<integer><unit>` grammar.
    #[error("duration must be terms such as 90s, 45m, or 2h (units: ms, s, m, h)")]
    Malformed,
    /// The duration is zero.
    #[error("duration must be greater than zero")]
    Zero,
    /// The duration exceeds the supported maximum.
    #[error("duration must not exceed 24h")]
    TooLong,
}

/// Parse a command deadline such as `45m`.
///
/// # Errors
///
/// Returns a [`DurationError`] when the text is malformed, zero, or longer
/// than [`MAX_TIMEOUT`].
///
/// # Examples
///
/// ```ignore
/// assert_eq!(parse_timeout("1h30m"), Ok(Duration::from_secs(5400)));
/// ```
pub(crate) fn parse_timeout(text: &str) -> Result<Duration, DurationError> {
    let duration = parse_duration(text)?;
    if duration.is_zero() {
        return Err(DurationError::Zero);
    }
    if duration > MAX_TIMEOUT {
        return Err(DurationError::TooLong);
    }
    Ok(duration)
}

/// Parse a duration without applying the deadline's bounds.
///
/// # Errors
///
/// Returns [`DurationError::Malformed`] when the text does not follow the
/// grammar.
///
/// # Examples
///
/// ```ignore
/// assert_eq!(parse_duration("250ms"), Ok(Duration::from_millis(250)));
/// ```
pub(crate) fn parse_duration(text: &str) -> Result<Duration, DurationError> {
    total_millis(text.trim()).map(Duration::from_millis)
}

/// Sum every `<integer><unit>` term in milliseconds, rejecting anything else.
fn total_millis(text: &str) -> Result<u64, DurationError> {
    let mut total: u64 = 0;
    let mut rest = text;
    while !rest.is_empty() {
        let (digits, after_digits) = split_while(rest, |character| character.is_ascii_digit());
        let (unit, after_unit) =
            split_while(after_digits, |character| character.is_ascii_lowercase());
        let count: u64 = digits.parse().map_err(|_| DurationError::Malformed)?;
        let scale = unit_millis(unit).ok_or(DurationError::Malformed)?;
        // Saturation keeps an absurd input an out-of-range error rather than
        // an arithmetic overflow.
        total = total.saturating_add(count.saturating_mul(scale));
        rest = after_unit;
    }
    if text.is_empty() {
        Err(DurationError::Malformed)
    } else {
        Ok(total)
    }
}

/// Split `text` after its longest prefix whose characters satisfy `accept`.
fn split_while(text: &str, accept: impl Fn(char) -> bool) -> (&str, &str) {
    let end = text
        .char_indices()
        .find(|(_, character)| !accept(*character))
        .map_or(text.len(), |(index, _)| index);
    text.split_at(end)
}

/// Milliseconds represented by one unit.
fn unit_millis(unit: &str) -> Option<u64> {
    match unit {
        "ms" => Some(1),
        "s" => Some(1_000),
        "m" => Some(60_000),
        "h" => Some(3_600_000),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    //! Tests for deadline parsing and bounds.

    use super::{DurationError, parse_duration, parse_timeout};
    use rstest::rstest;
    use std::time::Duration;

    #[rstest]
    #[case::seconds("90s", 90)]
    #[case::minutes("45m", 2700)]
    #[case::hours("2h", 7200)]
    #[case::compound("1h30m", 5400)]
    #[case::maximum("24h", 86_400)]
    #[case::surrounding_space(" 5m ", 300)]
    fn accepts_valid_durations(#[case] text: &str, #[case] seconds: u64) {
        assert_eq!(
            parse_timeout(text),
            Ok(Duration::from_secs(seconds)),
            "{text} should parse to {seconds} seconds"
        );
    }

    #[rstest]
    #[case::milliseconds("250ms", 250)]
    #[case::mixed("1s500ms", 1500)]
    #[case::zero_is_not_a_deadline_concern("0s", 0)]
    fn parses_unbounded_durations(#[case] text: &str, #[case] millis: u64) {
        assert_eq!(
            parse_duration(text),
            Ok(Duration::from_millis(millis)),
            "{text} should parse to {millis} milliseconds"
        );
    }

    #[rstest]
    #[case::empty("", DurationError::Malformed)]
    #[case::bare_number("45", DurationError::Malformed)]
    #[case::unknown_unit("3d", DurationError::Malformed)]
    #[case::upper_case_unit("5M", DurationError::Malformed)]
    #[case::unit_prefix_only("5mss", DurationError::Malformed)]
    #[case::unit_without_count("m", DurationError::Malformed)]
    #[case::fraction("1.5h", DurationError::Malformed)]
    #[case::negative("-5m", DurationError::Malformed)]
    #[case::trailing_number("1h30", DurationError::Malformed)]
    #[case::zero("0s", DurationError::Zero)]
    #[case::compound_zero("0h0m", DurationError::Zero)]
    #[case::just_over_maximum("24h1s", DurationError::TooLong)]
    #[case::overflowing("99999999999999999999h", DurationError::Malformed)]
    #[case::saturating("18446744073709551615h", DurationError::TooLong)]
    fn rejects_invalid_durations(#[case] text: &str, #[case] expected: DurationError) {
        assert_eq!(
            parse_timeout(text),
            Err(expected),
            "{text:?} should be rejected as {expected:?}"
        );
    }
}
