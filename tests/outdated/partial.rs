//! Verify partial GraphQL data is rejected at the PR command boundary.

use super::*;

/// The command must explain that it ignored data even for specialised errors.
#[rstest]
#[case::missing("NOT_FOUND", "pull request #1 not found", 3)]
#[case::limited("RATE_LIMITED", "rate limit", 1)]
#[tokio::test]
async fn partial_response_diagnostics(
    #[case] kind: &str,
    #[case] expected: &str,
    #[case] expected_exit: i32,
) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let response = serde_json::json!({
        "data": {"repository": {"pullRequest": null}},
        "errors": [{"type":kind,"path":["repository","pullRequest"],"message":"unavailable"}]
    });
    set_sequential_responder(&handler, vec![response.to_string(); 6])
        .expect("install sequential response script");
    let output = task::spawn_blocking(move || {
        let dir = tempfile::tempdir().expect("create config sandbox");
        isolated_vk_cmd(addr)
            .env("HOME", dir.path())
            .current_dir(dir.path())
            .args(["pr", PR_URL])
            .output()
            .expect("run the PR command")
    })
    .await
    .expect("join the command worker");
    shutdown.shutdown().await;
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(expected_exit),
        "partial data must follow the command exit contract: {diagnostic}"
    );
    assert!(
        diagnostic.contains(expected),
        "lost the original error: {diagnostic}"
    );
    assert!(
        diagnostic.contains("partial data discarded"),
        "missing partial data notice: {diagnostic}"
    );
}
