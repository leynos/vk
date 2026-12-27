//! Scripted response cases and references for command contracts.

pub(super) fn reference(command: &str, kind: &str) -> &'static str {
    if kind == "invalid" {
        return "not-a-reference";
    }
    if matches!(
        kind,
        "missing"
            | "null_nodes"
            | "null_entry"
            | "omitted_nodes"
            | "null_comment_list"
            | "omitted_comment_list"
            | "null_comment_entry"
            | "null_comment_id"
            | "paged_null_comment_list"
    ) {
        return "https://github.com/o/r/pull/83#discussion_r1";
    }
    match command {
        "pr" => "https://github.com/o/r/pull/83",
        "issue" => "https://github.com/o/r/issues/1",
        _ => "https://github.com/o/r/pull/83#discussion_r1",
    }
}
