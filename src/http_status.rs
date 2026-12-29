//! Classify HTTP responses through `status_class` into `1xx` through `5xx`
//! and `other`. Keep metric cardinality fixed for API client metrics, resolve
//! REST metrics and the watch adapter.

/// Classify every possible status value into a fixed label set.
pub(crate) fn status_class(status: u16) -> &'static str {
    match status {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        500..=599 => "5xx",
        _ => "other",
    }
}
