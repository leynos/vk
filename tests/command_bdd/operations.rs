//! Check operation identity independently of the scripted response sequence.

use serde_json::{Value, json};

/// Compare captured inputs with the fixture's repository and discussion.
pub(super) fn check(command: &str, requests: &[Value]) {
    let Some((first, rest)) = requests.split_first() else {
        return;
    };
    let (operation, number) = match command {
        "pr" => ("ThreadsQuery", 83),
        "issue" => ("IssueQuery", 1),
        "resolve" => ("ThreadForCommentQuery", 83),
        other => panic!("unknown fixture command {other}"),
    };
    assert_eq!(
        first.get("operationName"),
        Some(&json!(operation)),
        "first operation for {command}"
    );
    for (key, value) in [
        ("owner", json!("o")),
        ("name", json!("r")),
        ("number", json!(number)),
    ] {
        assert_eq!(
            first.get("variables").and_then(|values| values.get(key)),
            Some(&value),
            "{operation} variable {key}"
        );
    }
    if let ("pr", [reviews]) = (command, rest) {
        if reviews.get("operationName") == Some(&json!("CommentQuery")) {
            assert_eq!(
                reviews.get("variables"),
                Some(&json!({"id":"thread","cursor":"next"})),
                "an incomplete continuation must be requested exactly once"
            );
            return;
        }
        assert_eq!(
            reviews.get("operationName"),
            Some(&json!("ReviewsQuery")),
            "fetch submitted reviews after visible threads"
        );
        for key in ["owner", "name", "number"] {
            assert_eq!(
                reviews.get("variables").and_then(|values| values.get(key)),
                first.get("variables").and_then(|values| values.get(key)),
                "reviews must address the same {key}"
            );
        }
    } else if let [mutation] = rest {
        assert_eq!(command, "resolve", "only resolve has a second operation");
        assert_eq!(
            mutation.get("operationName"),
            Some(&json!("ResolveReviewThreadMutation")),
            "lookup must precede resolution"
        );
        assert_eq!(
            mutation.get("variables"),
            Some(&json!({"id":"t"})),
            "resolve the thread returned by the lookup"
        );
    }
}
