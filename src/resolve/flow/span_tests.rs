//! Interleave two futures to check span isolation at suspension points.
//!
//! The check runs in a process of its own. `tracing` caches, for the whole
//! process, whether a span's callsite is of interest, and a thread with no
//! subscriber that reaches the callsite first can cache that it is not.

use super::{CommentRef, in_resolve_span};
use crate::ref_parser::RepoInfo;
use std::process::Command;
use tracing::Span;

/// Set in the child process, which alone runs the interleaving.
const CHILD: &str = "VK_SPAN_INTERLEAVE_CHILD";

#[test]
fn suspended_resolution_leaves_the_sibling_outside_its_span() {
    let output = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "resolve::flow::span_tests::interleaving_child"])
        .env(CHILD, "1")
        .output()
        .expect("run the isolated interleaving");
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && report.contains("1 passed"),
        "isolated interleaving failed: {report}"
    );
}

#[tokio::test]
async fn interleaving_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let _subscriber = tracing::subscriber::set_default(tracing_subscriber::registry());
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let reference = CommentRef {
        repo: &repo,
        pull_number: 83,
        comment_id: 1,
    };
    let (release, suspended) = tokio::sync::oneshot::channel();
    let operation = in_resolve_span(reference, async {
        let parent = Span::current();
        assert_eq!(
            parent.metadata().map(tracing::Metadata::name),
            Some("resolve_comment"),
            "resolution must enter its named span"
        );
        suspended.await.expect("sibling releases resolution");
        assert_eq!(
            Span::current().id(),
            parent.id(),
            "resumption must restore the original span"
        );
    });
    let sibling = async {
        assert!(
            Span::current().is_none(),
            "sibling inherited the suspended resolution"
        );
        release.send(()).expect("resolution must be waiting");
    };
    tokio::join!(biased; operation, sibling);
}
