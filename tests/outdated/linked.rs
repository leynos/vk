//! Executable-boundary tests for links to one review discussion.

use super::{PR_URL, THREADS_BODY, isolated_vk_cmd, set_sequential_responder, start_mitm};
use assert_cmd::prelude::*;
use predicates::{prelude::PredicateBooleanExt, str::contains};
use rstest::rstest;
use tokio::task;

/// One linked discussion and the visibility outcome expected from the binary.
struct LinkedDiscussionCase {
    is_outdated: bool,
    is_resolved: bool,
    comment_id: u64,
    show_outdated: bool,
    expected_output: &'static str,
}

#[rstest]
#[case::current(LinkedDiscussionCase {
    is_outdated: false,
    is_resolved: false,
    comment_id: 7,
    show_outdated: false,
    expected_output: "obsolete",
})]
#[case::current_with_flag(LinkedDiscussionCase {
    is_outdated: false,
    is_resolved: false,
    comment_id: 7,
    show_outdated: true,
    expected_output: "obsolete",
})]
#[case::resolved(LinkedDiscussionCase {
    is_outdated: false,
    is_resolved: true,
    comment_id: 7,
    show_outdated: false,
    expected_output: "obsolete",
})]
#[case::resolved_with_flag(LinkedDiscussionCase {
    is_outdated: false,
    is_resolved: true,
    comment_id: 7,
    show_outdated: true,
    expected_output: "obsolete",
})]
#[case::outdated(LinkedDiscussionCase {
    is_outdated: true,
    is_resolved: false,
    comment_id: 7,
    show_outdated: false,
    expected_output: "--show-outdated",
})]
#[case::outdated_with_flag(LinkedDiscussionCase {
    is_outdated: true,
    is_resolved: false,
    comment_id: 7,
    show_outdated: true,
    expected_output: "obsolete",
})]
#[case::missing(LinkedDiscussionCase {
    is_outdated: true,
    is_resolved: false,
    comment_id: 8,
    show_outdated: false,
    expected_output: "comment 8 not found",
})]
#[case::missing_with_flag(LinkedDiscussionCase {
    is_outdated: true,
    is_resolved: false,
    comment_id: 8,
    show_outdated: true,
    expected_output: "comment 8 not found",
})]
#[tokio::test]
async fn linked_discussion_reports_its_visibility(#[case] case: LinkedDiscussionCase) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let mut response: serde_json::Value =
        serde_json::from_str(THREADS_BODY).expect("parse fixture");
    let thread = response
        .pointer_mut("/data/repository/pullRequest/reviewThreads/nodes/0")
        .expect("fixture contains a thread");
    thread["isOutdated"] = case.is_outdated.into();
    thread["isResolved"] = case.is_resolved.into();
    *thread
        .pointer_mut("/comments/nodes/0/url")
        .expect("first comment URL") = format!("{PR_URL}#discussion_r7").into();
    set_sequential_responder(
        &handler,
        vec![
            response.to_string(),
            include_str!("../fixtures/reviews_empty.json").to_owned(),
        ],
    )
    .expect("install sequential response script");
    let output = task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create sandbox");
        let mut cmd = isolated_vk_cmd(addr);
        cmd.current_dir(dir.path())
            .env("HOME", dir.path())
            .args(["pr", &format!("{PR_URL}#discussion_r{}", case.comment_id)]);
        if case.show_outdated {
            cmd.arg("-o");
        }
        cmd.output().expect("run vk pr")
    })
    .await;
    shutdown.shutdown().await;
    let assertion = output.expect("join command").assert();
    if case.comment_id == 8 {
        assertion
            .code(3)
            .stderr(contains(case.expected_output))
            .stdout(contains("obsolete").not());
    } else if case.is_outdated && !case.show_outdated {
        assertion
            .success()
            .stdout(contains(case.expected_output))
            .stdout(contains("This discussion is outdated."))
            .stdout(contains("obsolete").not());
    } else {
        assertion.success().stdout(contains(case.expected_output));
    }
}

#[rstest]
#[case::without_flag(false)]
#[case::with_flag(true)]
#[tokio::test]
async fn missing_discussion_in_an_empty_pull_request_exits_three(#[case] show_outdated: bool) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    set_sequential_responder(
        &handler,
        vec![include_str!("../fixtures/review_threads_empty.json").to_owned()],
    )
    .expect("install sequential response script");
    let output = task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create sandbox");
        let mut cmd = isolated_vk_cmd(addr);
        cmd.current_dir(dir.path())
            .env("HOME", dir.path())
            .args(["pr", &format!("{PR_URL}#discussion_r7")]);
        if show_outdated {
            cmd.arg("-o");
        }
        cmd.output().expect("run vk pr")
    })
    .await;
    shutdown.shutdown().await;

    output
        .expect("join command")
        .assert()
        .code(3)
        .stderr(contains("comment 7 not found"))
        .stdout(contains("No unresolved comments").not());
}
