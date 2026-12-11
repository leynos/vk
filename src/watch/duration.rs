//! Parse the `--timeout` duration and enforce its bounds.
//!
//! The accepted grammar is one or more `<integer><unit>` terms with the units
//! `s`, `m`, and `h`, for example `45m`, `2h`, or `1h30m`. The watch deadline
//! must be positive and no longer than 24 hours.

use std::time::Duration;
use thiserror::Error;

/// Deadline applied when neither the command line nor configuration sets one.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_mins(45);
/// Longest deadline accepted by the first release.
pub(crate) const MAX_TIMEOUT: Duration = Duration::from_hours(24);

/// Why a duration was rejected.
#[derive(Debug, Error, PartialEq, Eq, Clone, Copy)]
pub(crate) enum DurationError {
    /// The text does not follow the `<integer><unit>` grammar.
    #[error("duration must be terms such as 90s, 45m, or 2h (units: s, m, h)")]
    Malformed,
    /// The duration is zero.
    #[error("duration must be greater than zero")]
    Zero,
    /// The duration exceeds the supported maximum.
    #[error("duration must not exceed 24h")]
    TooLong,
}

/// Parse a watch deadline such as `45m`.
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
    let seconds = total_seconds(text.trim())?;
    if seconds == 0 {
        return Err(DurationError::Zero);
    }
    let duration = Duration::from_secs(seconds);
    if duration > MAX_TIMEOUT {
        return Err(DurationError::TooLong);
    }
    Ok(duration)
}

/// Sum every `<integer><unit>` term, rejecting anything else.
fn total_seconds(text: &str) -> Result<u64, DurationError> {
    let mut total: u64 = 0;
    let mut digits = String::new();
    let mut has_term = false;
    for character in text.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            continue;
        }
        let scale = unit_seconds(character).ok_or(DurationError::Malformed)?;
        let count: u64 = digits.parse().map_err(|_| DurationError::Malformed)?;
        digits.clear();
        has_term = true;
        // Saturation keeps an absurd input an out-of-range error rather than
        // an arithmetic overflow.
        total = total.saturating_add(count.saturating_mul(scale));
    }
    if has_term && digits.is_empty() {
        Ok(total)
    } else {
        Err(DurationError::Malformed)
    }
}

/// Seconds represented by one unit letter.
const fn unit_seconds(unit: char) -> Option<u64> {
    match unit {
        's' => Some(1),
        'm' => Some(60),
        'h' => Some(3600),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    //! Tests for deadline parsing and bounds.

    use super::{DurationError, parse_timeout};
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
    #[case::empty("", DurationError::Malformed)]
    #[case::bare_number("45", DurationError::Malformed)]
    #[case::unknown_unit("3d", DurationError::Malformed)]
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
