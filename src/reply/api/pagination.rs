//! Read GitHub pagination relations without trusting a continuation URL.

use crate::reply::Failure;
use crate::reply::outcome::WriteState;
use http::{HeaderMap, header};

/// A full final page can have only previous and first links. Reject unreadable
/// relations because an incomplete search cannot establish absence.
pub(super) fn has_next(headers: &HeaderMap) -> Result<bool, Failure> {
    for value in headers.get_all(header::LINK) {
        let links = value.to_str().map_err(|_| incomplete())?;
        if next_relation(links)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A single header may contain several comma-separated links.
fn next_relation(links: &str) -> Result<bool, Failure> {
    for link in links.split(',') {
        let (_, parameters) = link.split_once('>').ok_or_else(incomplete)?;
        let relation = parameters
            .split(';')
            .filter_map(|part| part.split_once('='))
            .find(|(key, _)| key.trim().eq_ignore_ascii_case("rel"))
            .map(|(_, value)| value.trim().trim_matches('"'))
            .filter(|value| !value.is_empty())
            .ok_or_else(incomplete)?;
        if relation
            .split_ascii_whitespace()
            .any(|rel| rel.eq_ignore_ascii_case("next"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Keep the write suppressed if pagination cannot be interpreted.
fn incomplete() -> Failure {
    Failure::unverified("duplicate_check_incomplete", WriteState::NotPosted)
}

#[cfg(test)]
mod tests {
    //! GitHub may combine relations or use multiple header lines.
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("<a>; rel=prev", Ok(false))]
    #[case("<a>; rel=prev, <b>; rel=\"next\"", Ok(true))]
    #[case("<b>; REL = \"next last\"", Ok(true))]
    #[case("unreadable", Err("duplicate_check_incomplete"))]
    fn reads_relations(#[case] link: &str, #[case] expected: Result<bool, &str>) {
        let mut headers = HeaderMap::new();
        headers.append(
            header::LINK,
            http::HeaderValue::from_static("<a>; rel=first"),
        );
        headers.append(header::LINK, link.parse().expect("valid test header"));
        assert_eq!(
            has_next(&headers).map_err(|error| error.code),
            expected,
            "unexpected pagination decision for {link}"
        );
    }
}
