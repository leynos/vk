//! Helper utilities for GraphQL request handling.

use serde_json::Value;
use tracing::warn;

/// Maximum number of response body characters retained before truncation.
///
/// Truncated snippets append an ellipsis, so the stored excerpt can reach this
/// limit plus three characters.
pub const BODY_SNIPPET_LEN: usize = 500;
/// Maximum number of characters to keep when logging request payload snippets.
///
/// Used for redacted GraphQL payloads to balance context and log size.
pub(super) const REQUEST_SNIPPET_LEN: usize = 1024;
/// Maximum number of characters to keep when logging individual value snippets.
///
/// The shorter length avoids overwhelming error messages with long values.
pub(super) const VALUE_SNIPPET_LEN: usize = 200;

/// Trim `text` to `max` characters, appending `...` when truncated.
///
/// Returns an empty string when `max` is zero.
#[must_use]
pub fn snippet(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out = text.chars().take(max).collect::<String>();
        out.push_str("...");
        out
    }
}

/// Recursively redact sensitive values from a JSON structure.
fn redact_sensitive(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if matches!(
                    k.to_ascii_lowercase().as_str(),
                    "token"
                        | "authorization"
                        | "password"
                        | "secret"
                        | "access_token"
                        | "refresh_token"
                        | "api_key"
                        | "apikey"
                        | "bearer"
                        | "auth"
                        | "credentials"
                        | "credential"
                        | "private_key"
                ) {
                    *v = Value::String("<redacted>".into());
                } else {
                    redact_sensitive(v);
                }
            }
        }
        Value::Array(arr) => arr.iter_mut().for_each(redact_sensitive),
        _ => {}
    }
}

/// Build a snippet of the redacted GraphQL payload.
///
/// Falls back to a placeholder when serialisation fails, logging the error.
pub(super) fn payload_snippet(payload: &Value) -> String {
    let mut redacted = payload.clone();
    redact_sensitive(&mut redacted);
    let json = match serde_json::to_string(&redacted) {
        Ok(s) => s,
        Err(e) => {
            warn!("Failed to serialise redacted payload: {e}");
            "<failed to serialise payload>".into()
        }
    };
    snippet(&json, REQUEST_SNIPPET_LEN)
}

#[cfg(test)]
mod tests {
    //! Tests for the GraphQL client helpers.

    use super::{payload_snippet, snippet};

    use proptest::prelude::*;
    use rstest::rstest;
    use serde_json::json;

    proptest! {
        #[test]
        fn snippets_are_character_bounded_for_unicode(text in any::<String>(), max in 0_usize..600) {
            let result = snippet(&text, max);
            let expected_max = if max == 0 { 0 } else { max + 3 };
            prop_assert!(result.chars().count() <= expected_max,
                "snippet exceeds {expected_max} characters for max {max}");
            if text.chars().count() <= max {
                prop_assert_eq!(result, text, "short text must remain unchanged");
            }
        }
    }

    #[rstest]
    #[case("", 3, "")]
    #[case("abc", 0, "")]
    #[case("abc", 3, "abc")]
    #[case("abcd", 3, "abc...")]
    #[case("👍👍👍", 2, "👍👍...")]
    fn snippet_cases(#[case] text: &str, #[case] max: usize, #[case] expected: &str) {
        assert_eq!(snippet(text, max), expected);
    }

    #[test]
    fn payload_snippet_redacts_sensitive_fields() {
        let payload = json!({
            "query": "query { viewer { login } }",
            "variables": {
                "token": "secret",
                "nested": {
                    "password": "p",
                    "api_key": "api-key-123"
                },
                "access_token": "access-789",
                "credentials": "creds-000",
                "private_key": "private-456"
            }
        });
        let snip = payload_snippet(&payload);
        assert!(!snip.contains("secret"));
        assert!(!snip.contains(":\"p\""));
        assert!(!snip.contains("api-key-123"));
        assert!(!snip.contains("access-789"));
        assert!(!snip.contains("creds-000"));
        assert!(!snip.contains("private-456"));
        assert!(snip.contains("<redacted>"));
    }
}
